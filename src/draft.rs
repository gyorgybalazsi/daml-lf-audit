//! `lfaudit lean --draft` (#126): ask Claude for proofs of the theorems that
//! `lfaudit lean`'s automation leaves open, and keep only those Lean accepts.
//!
//! Each round sends every open theorem, with the model and the Lean file, to
//! the Claude Messages API, splices each draft into the theorem's proof,
//! checks the whole file with Lean once, and sends Lean's errors back for
//! the theorems still open, up to a bounded number of rounds. A draft only
//! fills the proof: the statement, and the guard that pins the theorem to
//! its action (`guard_hyp`), stay as `lfaudit lean` wrote them. A theorem
//! counts as proved only by `lean::verdicts`: its `#print axioms` lists
//! Lean's standard axioms and nothing else, so `sorry` or a new axiom keeps
//! it open.
//!
//! The HTTP client follows gyorgybalazsi/chess-tutor's
//! `crates/chess-core/src/claude.rs` (read 2026-12-22): blocking `ureq`,
//! the key only in memory and never printed, a cached system prompt, the
//! server-side refusal fallback, and a few retries on 429 and 5xx.

use crate::lean::{verdicts, Theorem};
use serde_json::{json, Value};
use std::time::Duration;

pub const API_URL: &str = "https://api.anthropic.com/v1/messages";
/// Overrides the API's host, as the Anthropic SDKs do (a proxy, or a stub).
pub const BASE_URL_VAR: &str = "ANTHROPIC_BASE_URL";
pub const API_VERSION: &str = "2026-10-21";
/// The latest Claude model (2026-12-22).
pub const MODEL: &str = "claude-opus-5-6";
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";
/// The largest model sent to Claude, in bytes.
const MAX_MODEL_BYTES: usize = 600_000;
/// The environment variable the key is read from.
pub const KEY_VAR: &str = "ANTHROPIC_API_KEY";

/// An API key that never prints itself.
pub struct ApiKey(String);

impl ApiKey {
    /// The key from `ANTHROPIC_API_KEY`, if it is set and not blank.
    pub fn from_env() -> Option<ApiKey> {
        std::env::var(KEY_VAR).ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).map(ApiKey)
    }
}

impl std::fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ApiKey(<redacted>)")
    }
}

/// One message of a conversation with Claude.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub role: &'static str,
    pub text: String,
}

/// The Claude API, or a stub in tests.
pub trait Api {
    /// Claude's answer to `messages`, after the system prompt `system`.
    fn send(&self, system: &str, messages: &[Message]) -> Result<String, String>;
}

/// The Messages API over HTTP.
pub struct Claude {
    key: ApiKey,
    agent: ureq::Agent,
    url: String,
}

impl Claude {
    pub fn new(key: ApiKey) -> Claude {
        let config = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(600)))
            .http_status_as_error(false)
            .build();
        let url = match std::env::var(BASE_URL_VAR) {
            Ok(base) if !base.trim().is_empty() => format!("{}/v1/messages", base.trim().trim_end_matches('/')),
            _ => API_URL.to_string(),
        };
        Claude { key, agent: config.into(), url }
    }
}

/// The request body: the system prompt cached (it holds the model and the
/// Lean file, identical across theorems and rounds), adaptive thinking at
/// high effort, and the server-side fallback for a refused request.
pub fn body(system: &str, messages: &[Message]) -> Value {
    let messages: Vec<Value> = messages.iter().map(|m| json!({"role": m.role, "content": m.text})).collect();
    json!({
        "model": MODEL,
        "max_tokens": 16000,
        "system": [{"type": "text", "text": system, "cache_control": {"type": "ephemeral"}}],
        "messages": messages,
        "thinking": {"type": "adaptive"},
        "output_config": {"effort": "high"},
        "fallbacks": "default",
    })
}

/// The visible text of a Messages API response.
pub fn reply_text(v: &Value) -> Result<String, String> {
    match v["stop_reason"].as_str() {
        Some("refusal") => return Err("Claude declined to answer".into()),
        Some("max_tokens") => return Err("the answer was cut off at the token limit".into()),
        _ => {}
    }
    let blocks = v["content"].as_array().ok_or("unexpected response from the Claude API: no content")?;
    Ok(blocks.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).collect())
}

impl Api for Claude {
    fn send(&self, system: &str, messages: &[Message]) -> Result<String, String> {
        let body = body(system, messages);
        let mut attempt = 0;
        loop {
            attempt += 1;
            let mut response = self
                .agent
                .post(&self.url)
                .header("x-api-key", &self.key.0)
                .header("anthropic-version", API_VERSION)
                .header("anthropic-beta", FALLBACK_BETA)
                .header("content-type", "application/json")
                .send_json(&body)
                .map_err(|e| format!("network error: {e}"))?;
            let status = response.status().as_u16();
            let value: Value = response.body_mut().read_json().map_err(|e| format!("unexpected response: {e}"))?;
            if status == 200 {
                return reply_text(&value);
            }
            if (status == 429 || status >= 500) && attempt < 3 {
                std::thread::sleep(Duration::from_secs(2u64.pow(attempt)));
                continue;
            }
            let message = value["error"]["message"].as_str().unwrap_or("unknown error");
            return Err(format!("Claude API error {status}: {message}"));
        }
    }
}

/// How a theorem ended up.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// `lfaudit lean`'s own tactic proved it.
    Automation,
    /// A Claude draft proved it, at this round (1-based).
    Claude(usize),
    /// Still open; the last error Claude's drafts got, if any.
    Open(Option<String>),
}

/// Where a draft goes in a theorem: the lines it replaces and their indent.
struct Slot {
    start: usize,
    end: usize,
    indent: &'static str,
}

/// The theorem's text in `lean`: from `theorem <name> ` to its `#print axioms`.
fn block(lean: &str, name: &str) -> Option<(usize, usize)> {
    let start = lean.find(&format!("\ntheorem {name} "))? + 1;
    let end = start + lean[start..].find(&format!("\n#print axioms {name}\n"))?;
    Some((start, end))
}

/// The proof lines a draft replaces. In a theorem about one action, those
/// after the `guard_hyp` line of the action's case, up to the line that rules
/// out the other actions; otherwise the whole proof after `:= by`.
fn slot(lean: &str, name: &str) -> Option<Slot> {
    let (start, end) = block(lean, name)?;
    let text = &lean[start..end];
    if let Some(g) = text.find("\n    guard_hyp ha : ") {
        let from = start + g + 1 + text[g + 1..].find('\n')? + 1;
        let to = start + text.find("\n  all_goals (dsimp only at ha;")? + 1;
        return Some(Slot { start: from, end: to, indent: "    " });
    }
    let from = start + text.find(":= by\n")? + ":= by\n".len();
    Some(Slot { start: from, end, indent: "  " })
}

/// The tactics of a reply: its first ```lean block, else the whole text.
pub fn tactics(reply: &str) -> String {
    let body = reply
        .split("```lean")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap_or(reply);
    let lines: Vec<&str> = body.lines().collect();
    let first = lines.iter().position(|l| !l.trim().is_empty()).unwrap_or(lines.len());
    let last = lines.iter().rposition(|l| !l.trim().is_empty()).map_or(first, |i| i + 1);
    let lines = &lines[first..last];
    // Keep the draft's own relative indentation.
    let common = lines.iter().filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    lines.iter().map(|l| if l.len() >= common { &l[common..] } else { l.trim_start() }).collect::<Vec<_>>().join("\n")
}

/// Words that start a Lean command, not a tactic. After a parse error Lean
/// resumes at the next command, so a draft holding one could declare
/// notation that changes what a later statement means. `open ... in` and
/// `set_option ... in` are tactics too, and allowed.
const COMMANDS: [&str; 30] = [
    "axiom", "theorem", "lemma", "def", "abbrev", "instance", "example", "structure", "inductive",
    "class", "notation", "infix", "infixl", "infixr", "prefix", "postfix", "macro", "macro_rules",
    "syntax", "elab", "elab_rules", "attribute", "namespace", "section", "end", "variable",
    "universe", "import", "noncomputable", "opaque",
];

/// The first command word a draft holds at the start of a line, if any.
pub fn command_in(draft: &str) -> Option<String> {
    for line in draft.lines() {
        let t = line.trim_start();
        let word: String = t.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        let in_tactic = (t.starts_with("open ") || t.starts_with("set_option ")) && t.contains(" in");
        if t.starts_with('#') || t.starts_with("@[") || t.starts_with("private ") || t.starts_with("local ")
            || t.starts_with("scoped ") || (!in_tactic && (word == "open" || word == "set_option"))
            || COMMANDS.contains(&word.as_str())
        {
            return Some(t.split_whitespace().next().unwrap_or(t).to_string());
        }
    }
    None
}

/// `lean` with `draft` in `name`'s slot, every line indented into the proof
/// so that no line of the draft can end the theorem or start a command.
fn splice(lean: &str, name: &str, draft: &str) -> Option<String> {
    let s = slot(lean, name)?;
    let body: String = draft.lines().map(|l| format!("{}{l}\n", s.indent)).collect();
    Some(format!("{}{}{}", &lean[..s.start], body, &lean[s.end..]))
}

/// Lean's error messages that fall within `name`'s lines of `lean`, at most
/// `limit` bytes. A message starts at a `<file>:<line>:<col>: error` line.
fn errors_for(lean: &str, output: &str, name: &str, limit: usize) -> String {
    let Some((start, end)) = block(lean, name) else { return String::new() };
    let first = lean[..start].lines().count() + 1;
    let last = lean[..end].lines().count() + 1;
    let mut out = String::new();
    let mut keep = false;
    for line in output.lines() {
        let at = line
            .split(':')
            .nth(1)
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|_| line.contains(": error") || line.contains(": warning"));
        if let Some(n) = at {
            keep = line.contains(": error") && n >= first && n <= last;
        }
        if keep && out.len() + line.len() < limit {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

const SYSTEM: &str = "You prove Lean 4 theorems that `lfaudit lean` states about a Quint model of a Daml \
application. Quint's Veil backend embeds the model in Lean (`quint_module`, `#gen_steps`): each Quint \
action is a constructor of `Step`, each state variable a field of `State`, Quint maps are `Quint.Map` \
(`Std.ExtTreeMap`) and sets `Quint.Set` (`Std.ExtTreeSet`). The file's own lemmas (namespace \
`LfauditSums` and `Lfaudit`: `S`, `S_put`, `S_erase`, `mem_erase`, ...) are available. You are given \
the model, the Lean file, the theorem and the place in its proof where your tactics go, and on a \
retry Lean's errors for your last attempt. Answer with the tactics only, in one ```lean block, \
indented relative to the first line of the block. Do not use sorry, admit, native_decide or new \
axioms, and do not restate the theorem: a proof counts only when Lean's kernel accepts it on the \
standard axioms. If you believe the theorem is false, say so in one sentence after the block.";

/// The first request for `name`: the theorem as the file states it, with
/// a marker where the tactics go.
fn ask(lean: &str, name: &str) -> String {
    let marked = splice(lean, name, "-- YOUR TACTICS HERE").unwrap_or_default();
    let (start, end) = block(&marked, name).unwrap_or((0, 0));
    format!(
        "Prove `{name}`. Its statement and proof skeleton, with the place for your tactics marked:\n\n\
         ```lean\n{}\n```",
        &marked[start..end]
    )
}

/// Draft proofs for the open theorems of `lean`, given Lean's `output` for
/// it. `check` runs Lean on a version of the file and returns its output.
/// Returns the file with every accepted draft in place, and each theorem's
/// outcome.
pub fn draft(
    api: &dyn Api,
    module: &str,
    model: &str,
    lean: &str,
    output: &str,
    theorems: &[Theorem],
    rounds: usize,
    check: &mut dyn FnMut(&str) -> String,
    log: &mut dyn FnMut(&str),
) -> (String, Vec<(String, Outcome)>) {
    let mut outcome: Vec<(String, Outcome)> = verdicts(module, output, theorems)
        .into_iter()
        .map(|(n, p)| (n, if p { Outcome::Automation } else { Outcome::Open(None) }))
        .collect();
    // A Splice-sized model (megabytes) would crowd out the rest; the Lean
    // file names it, and the theorems' own text says what they are about.
    let model = if model.len() <= MAX_MODEL_BYTES {
        format!("```quint\n{model}\n```")
    } else {
        log(&format!("the model ({} bytes) is too large to send; Claude sees the Lean file only", model.len()));
        "(left out: too large)".to_string()
    };
    let system = format!("{SYSTEM}\n\nThe Quint model:\n\n{model}\n\nThe Lean file:\n\n```lean\n{lean}\n```");
    // One conversation per open theorem, continued with Lean's errors.
    let mut talks: Vec<(String, Vec<Message>)> = outcome
        .iter()
        .filter(|(n, o)| matches!(o, Outcome::Open(_)) && slot(lean, n).is_some())
        .map(|(n, _)| (n.clone(), vec![Message { role: "user", text: ask(lean, n) }]))
        .collect();
    let mut accepted = lean.to_string();
    for round in 1..=rounds {
        if talks.is_empty() {
            break;
        }
        let mut trial = accepted.clone();
        let mut sent = Vec::new();
        for (name, msgs) in &mut talks {
            log(&format!("round {round}: asking Claude for {name}"));
            match api.send(&system, msgs) {
                Ok(reply) => {
                    let t = tactics(&reply);
                    msgs.push(Message { role: "assistant", text: reply });
                    if let Some(c) = command_in(&t) {
                        log(&format!("round {round}: {name}: the draft holds the command `{c}`; not checked"));
                        set(&mut outcome, name, Outcome::Open(Some(format!("the draft holds the command `{c}`"))));
                        msgs.push(Message {
                            role: "user",
                            text: format!("Your answer holds the Lean command `{c}`. Send tactics only, for the marked place."),
                        });
                        continue;
                    }
                    if let Some(next) = splice(&trial, name, &t) {
                        trial = next;
                        sent.push(name.clone());
                    }
                }
                // The conversation stays as it was; the next round asks again.
                Err(e) => log(&format!("round {round}: {name}: {e}")),
            }
        }
        // Every request failed: nothing to check; the next round asks again.
        if sent.is_empty() {
            continue;
        }
        log(&format!("round {round}: checking {} draft(s) with Lean", sent.len()));
        let out = check(&trial);
        let v = verdicts(module, &out, theorems);
        let mut still = Vec::new();
        for (name, mut msgs) in std::mem::take(&mut talks) {
            if !sent.contains(&name) {
                still.push((name, msgs));
                continue;
            }
            let proved = v.iter().any(|(n, p)| n == &name && *p);
            if proved {
                // Keep this draft: copy its proof into the accepted file.
                if let Some(s) = slot(&trial, &name) {
                    let draft_text: String = trial[s.start..s.end]
                        .lines()
                        .map(|l| l.strip_prefix(s.indent).unwrap_or(l))
                        .collect::<Vec<_>>()
                        .join("\n");
                    if let Some(next) = splice(&accepted, &name, &draft_text) {
                        accepted = next;
                    }
                }
                set(&mut outcome, &name, Outcome::Claude(round));
                continue;
            }
            let errs = errors_for(&trial, &out, &name, 6000);
            let why = if errs.is_empty() {
                "Lean did not accept the proof (its #print axioms lists sorryAx or another axiom), but reported no error inside the theorem.".to_string()
            } else {
                errs
            };
            set(&mut outcome, &name, Outcome::Open(Some(why.clone())));
            if msgs.last().is_some_and(|m| m.role == "assistant") {
                msgs.push(Message { role: "user", text: format!("Lean rejected that proof:\n\n```\n{why}```\n\nTry again.") });
            }
            still.push((name, msgs));
        }
        talks = still;
    }
    (accepted, outcome)
}

fn set(outcome: &mut [(String, Outcome)], name: &str, o: Outcome) {
    if let Some(e) = outcome.iter_mut().find(|(n, _)| n == name) {
        e.1 = o;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// Replies in order, and records every conversation it was sent.
    struct Stub {
        replies: RefCell<Vec<Result<String, String>>>,
        seen: RefCell<Vec<Vec<Message>>>,
    }

    impl Stub {
        fn new(replies: Vec<Result<&str, &str>>) -> Stub {
            Stub {
                replies: RefCell::new(replies.into_iter().rev().map(|r| r.map(String::from).map_err(String::from)).collect()),
                seen: RefCell::new(Vec::new()),
            }
        }
    }

    impl Api for Stub {
        fn send(&self, _system: &str, messages: &[Message]) -> Result<String, String> {
            self.seen.borrow_mut().push(messages.to_vec());
            self.replies.borrow_mut().pop().unwrap_or(Err("no more replies".into()))
        }
    }

    const FILE: &str = "import Quint\n\n\
        theorem a_conserves {th : T} (h : Step th s s') (ha : s'.lastAction = \"A.x\") :\n    P := by\n  \
        cases h\n  case A_x =>\n    dsimp only at ha\n    guard_hyp ha : \"A.x\" = \"A.x\"\n    try dsimp only\n    \
        all_goals grind\n  all_goals (dsimp only at ha; exact absurd ha (by simp))\n\n#print axioms a_conserves\n\n\
        theorem ids_below {th : T} :\n    Q := by\n  grind\n\n#print axioms ids_below\n\nend m\n";

    fn th(n: &str) -> Theorem {
        Theorem { name: n.into(), claim: String::new() }
    }

    /// A stand-in for Lean: a theorem is proved when its proof contains
    /// `good`, and an error is reported at the first line of a bad draft.
    fn fake_lean(file: &str) -> String {
        let mut out = String::new();
        for name in ["a_conserves", "ids_below"] {
            let (s, e) = block(file, name).unwrap();
            let text = &file[s..e];
            if text.contains("good") {
                out += &format!("'m.{name}' depends on axioms: [propext, Classical.choice, Quot.sound]\n");
            } else {
                let line = file[..s].lines().count() + 1 + text.lines().position(|l| l.contains("bad")).unwrap_or(0);
                out += &format!("f.lean:{line}:4: error: unsolved goals\n  ⊢ P\n");
                out += &format!("'m.{name}' depends on axioms: [propext, sorryAx]\n");
            }
        }
        out
    }

    #[test]
    fn a_failed_draft_gets_lean_errors_back_and_a_good_one_is_kept() {
        let api = Stub::new(vec![
            Ok("```lean\nbad_tactic\n```"),
            Ok("Here:\n```lean\n  simp\n    exact good\n```\nDone."),
        ]);
        let theorems = [th("a_conserves"), th("ids_below")];
        let initial = "'m.ids_below' depends on axioms: [propext]\n";
        let mut runs = Vec::new();
        let (file, outcome) = draft(&api, "m", "module m {}", FILE, initial, &theorems, 3, &mut |f| {
            runs.push(f.to_string());
            fake_lean(f)
        }, &mut |_| {});
        assert_eq!(outcome, vec![("a_conserves".into(), Outcome::Claude(2)), ("ids_below".into(), Outcome::Automation)]);
        assert_eq!(runs.len(), 2, "one Lean run per round");
        // The second request carries the first draft and Lean's error at it.
        let seen = api.seen.borrow();
        assert_eq!(seen.len(), 2);
        assert!(seen[0][0].text.contains("-- YOUR TACTICS HERE") && seen[0][0].text.contains("guard_hyp"));
        assert_eq!(seen[1][1].role, "assistant");
        assert!(seen[1][2].text.contains("error: unsolved goals"), "{}", seen[1][2].text);
        // The kept draft sits after the guard, indented into the case, and
        // the statement, the guard and the other theorem are unchanged.
        assert!(file.contains("    guard_hyp ha : \"A.x\" = \"A.x\"\n    simp\n      exact good\n  all_goals (dsimp only at ha;"), "{file}");
        assert!(!file.contains("bad_tactic"));
        assert!(file.contains("theorem ids_below {th : T} :\n    Q := by\n  grind\n"));
    }

    #[test]
    fn the_rounds_are_bounded_and_an_unproved_theorem_stays_open() {
        let api = Stub::new(vec![Ok("```lean\nbad\n```"), Ok("```lean\nbad again\n```"), Ok("```lean\ngood\n```")]);
        let mut runs = 0;
        let (file, outcome) = draft(&api, "m", "", FILE, "", &[th("a_conserves")], 2, &mut |f| {
            runs += 1;
            fake_lean(f)
        }, &mut |_| {});
        assert_eq!(runs, 2);
        assert_eq!(api.seen.borrow().len(), 2, "no request after the last round");
        assert!(matches!(&outcome[0].1, Outcome::Open(Some(e)) if e.contains("unsolved goals")));
        assert_eq!(file, FILE, "a rejected draft is not kept");
    }

    #[test]
    fn a_whole_proof_is_replaced_where_there_is_no_guard() {
        let api = Stub::new(vec![Ok("```lean\nexact good\n```")]);
        let (file, outcome) = draft(&api, "m", "", FILE, "", &[th("ids_below")], 3, &mut |f| fake_lean(f), &mut |_| {});
        assert_eq!(outcome[0].1, Outcome::Claude(1));
        assert!(file.contains("theorem ids_below {th : T} :\n    Q := by\n  exact good\n\n#print axioms ids_below\n"), "{file}");
    }

    #[test]
    fn an_api_error_is_logged_and_the_question_is_asked_again() {
        let api = Stub::new(vec![Err("Claude API error 529: overloaded"), Ok("```lean\ngood\n```")]);
        let mut log = Vec::new();
        let (_, outcome) = draft(&api, "m", "", FILE, "", &[th("a_conserves")], 3, &mut |f| fake_lean(f), &mut |l| {
            log.push(l.to_string())
        });
        assert_eq!(outcome[0].1, Outcome::Claude(2));
        assert!(log.iter().any(|l| l.contains("529")));
        let seen = api.seen.borrow();
        assert_eq!(seen[1], seen[0], "the same question again");
    }

    #[test]
    fn a_draft_cannot_leave_the_proof() {
        // Lines at column 0 are indented into the proof, so they cannot end
        // the theorem or add a command such as an axiom.
        let s = splice(FILE, "ids_below", "trivial\naxiom cheat : False").unwrap();
        assert!(s.contains("\n  trivial\n  axiom cheat : False\n"));
        assert!(!s.contains("\naxiom"));
    }

    #[test]
    fn a_draft_with_a_command_is_not_checked_and_claude_is_told() {
        let api = Stub::new(vec![Ok("```lean\nnotation \"P\" => True\ntrivial\n```"), Ok("```lean\ngood\n```")]);
        let mut runs = 0;
        let (_, outcome) = draft(&api, "m", "", FILE, "", &[th("a_conserves")], 3, &mut |f| {
            runs += 1;
            assert!(!f.contains("notation"));
            fake_lean(f)
        }, &mut |_| {});
        assert_eq!(outcome[0].1, Outcome::Claude(2));
        assert_eq!(runs, 1, "the first round had nothing to check");
        assert!(api.seen.borrow()[1][2].text.contains("the Lean command `notation`"));
        for (d, c) in [("  axiom x : False", Some("axiom")), ("@[simp] theorem t : True := trivial", Some("@[simp]")),
                       ("#print axioms", Some("#print")), ("open Foo", Some("open")), ("open Foo in simp", None),
                       ("set_option maxHeartbeats 0 in grind", None), ("simp [end_lemma]", None), ("exact h.end", None)] {
            assert_eq!(command_in(d).as_deref(), c, "{d}");
        }
    }

    #[test]
    fn the_request_and_the_reply_follow_the_messages_api() {
        let b = body("sys", &[Message { role: "user", text: "hi".into() }]);
        assert_eq!(b["model"], MODEL);
        assert_eq!(b["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(b["thinking"]["type"], "adaptive");
        assert_eq!(b["output_config"]["effort"], "high");
        assert_eq!(b["fallbacks"], "default");
        assert_eq!(b["messages"][0]["content"], "hi");
        let v = json!({"stop_reason": "end_turn", "content": [{"type": "thinking", "thinking": ""}, {"type": "text", "text": "ok"}]});
        assert_eq!(reply_text(&v).unwrap(), "ok");
        assert!(reply_text(&json!({"stop_reason": "refusal", "content": []})).is_err());
        assert!(reply_text(&json!({"stop_reason": "max_tokens", "content": []})).is_err());
        assert_eq!(format!("{:?}", ApiKey("sk-ant-secret".into())), "ApiKey(<redacted>)");
    }
}
