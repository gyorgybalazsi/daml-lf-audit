//! `lfaudit lean` (#125): standard theorems about one choice, stated in Lean
//! over Veil's embedding of the Quint model that `lfaudit quint` generates
//! (docs/design/125-lean.md).
//!
//! The output is two files: the model, with its domains (`PARTIES`, `NUMS`,
//! ...) turned into Quint `const`s so every theorem holds for every value of
//! them, and a Lean file that loads the model with Veil's `quint_module`,
//! states the theorems and tries one generic proof for each. Whether a proof
//! went through is read from Lean's `#print axioms` output (`verdicts`).

use crate::quint::{FieldKind, Output};
use std::collections::BTreeMap;
use std::fmt::Write;

/// The library the theorems use, written into every Lean file.
const LIBRARY: &str = include_str!("lean_lib.lean");

/// The model's domains that become Quint `const`s.
const DOMAINS: [&str; 5] = ["PARTIES", "AMOUNTS", "NUMS", "TIMES", "DISCLOSED"];

/// The axioms a proof may rest on: Lean's standard ones. `sorryAx` (an open
/// or failed proof) or anything else makes a theorem open.
const STANDARD_AXIOMS: [&str; 3] = ["propext", "Classical.choice", "Quot.sound"];

pub struct Options {
    /// The choice, as the model's `lastAction` names it (`Iou.Split`) or as
    /// its Quint action (`Iou_Split`).
    pub choice: String,
    /// The field whose sum the choice should keep; default: the choice's
    /// template's only Numeric field. Without one, no conservation theorem.
    pub conserve: Option<String>,
    /// Also state conservation per value of this field (`issuer`).
    pub by: Option<String>,
}

pub struct Theorem {
    pub name: String,
    /// What the theorem says, in words, for the report.
    pub claim: String,
}

pub struct LeanOut {
    /// The choice's Quint action (`Iou_Split`), which names the Lean file.
    pub action: String,
    /// File name of the model (`<module>.qnt`), which the Lean file names.
    pub model_file: String,
    pub model: String,
    pub lean: String,
    pub theorems: Vec<Theorem>,
    /// Caveats for the report: a choice with paths left out or values
    /// approximated, a template left out of a theorem, ...
    pub notes: Vec<String>,
}

/// Each Quint action of the model with the `lastAction` literals it assigns.
fn action_names(text: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("  action ") {
            let name = rest.split([' ', '=']).next().unwrap_or("").to_string();
            out.push((name, Vec::new()));
        } else if let Some(i) = line.find("lastAction' = \"") {
            let lit = &line[i + "lastAction' = \"".len()..];
            if let (Some(end), Some(last)) = (lit.find('"'), out.last_mut()) {
                let l = lit[..end].to_string();
                if !last.1.contains(&l) {
                    last.1.push(l);
                }
            }
        }
    }
    out
}

/// The model with its domains as `const`s, and the Lean parameters Veil
/// gives a theorem for them: one per domain the model uses, in the order the
/// model declares them.
fn with_consts(text: &str) -> (String, Vec<(String, &'static str)>) {
    let mut model = String::with_capacity(text.len());
    let mut declared: Vec<(String, &'static str)> = Vec::new();
    for line in text.lines() {
        let mut done = false;
        for d in DOMAINS {
            let prefix = format!("  pure val {d}: ");
            if let Some(rest) = line.strip_prefix(&prefix) {
                let ty = rest.split(" = ").next().unwrap_or("").trim();
                let lean = match ty {
                    "Set[str]" => "Std.ExtTreeSet String compare",
                    "Set[int]" => "Std.ExtTreeSet Int compare",
                    "bool" => "Bool",
                    _ => continue,
                };
                let _ = writeln!(model, "  const {d}: {ty}");
                declared.push((d.to_string(), lean));
                done = true;
            }
        }
        if !done {
            model.push_str(line);
            model.push('\n');
        }
    }
    // Veil makes a parameter only of a constant that something uses.
    let used = declared
        .into_iter()
        .filter(|(d, _)| {
            model.match_indices(d.as_str()).any(|(i, _)| {
                let before = model[..i].chars().next_back();
                let after = model[i + d.len()..].chars().next();
                let word = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                !word(before) && !word(after) && !model[..i].ends_with("const ")
            })
        })
        .collect();
    (model, used)
}

/// The range of a field's Daml type, as a Lean condition on the model's int
/// `v`: Int64, or `Numeric n` (at most 38 digits, `n` of them after the
/// point) stored at scale 10. From the Daml-LF spec,
/// `community/daml-lf/spec/daml-lf-2.rst` in `digital-asset/canton` (read
/// 2026-12-22): Int64 literals lie between −2⁶³ and 2⁶³−1; `BTyNumeric` has
/// "precision 38, parametric scale between 0 and 37".
fn range(kind: FieldKind, v: &str) -> Option<String> {
    match kind {
        FieldKind::Int => Some(format!("-9223372036854775808 ≤ {v} ∧ {v} ≤ 9223372036854775807")),
        FieldKind::Numeric(n) if n <= 37 => {
            let e = 48 - n as i64;
            Some(format!("-(10:Int)^{e} < {v} ∧ {v} < (10:Int)^{e}"))
        }
        _ => None,
    }
}

/// The Quint action of `choice` and the one `lastAction` literal it sets.
fn pick_action(text: &str, choice: &str) -> Result<(String, String), String> {
    let actions = action_names(text);
    let hit = actions
        .iter()
        .find(|(n, lits)| n == choice || lits.iter().any(|l| l == choice))
        .ok_or_else(|| {
            let known: Vec<&str> = actions
                .iter()
                .filter(|(n, _)| n != "init" && n != "step")
                .flat_map(|(_, l)| l.iter().map(String::as_str))
                .collect();
            format!("no action {choice} in the model; it has: {}", known.join(", "))
        })?;
    match hit.1.as_slice() {
        [one] => Ok((hit.0.clone(), one.clone())),
        _ => Err(format!("action {} does not set lastAction to one literal", hit.0)),
    }
}

/// The string tables of `lfaudit quint` (`STR_RANK`, `STR_SPLIT`,
/// `STR_CHARS`) list the model's own literals only. Under Veil a lookup of
/// any other string gives a default (rank 0, no characters) where the
/// simulator stops, and `strSplit` gives "no split" for it in both, so with
/// `PARTIES` a parameter, a theorem over a model that uses them would be
/// about one branch of each comparison or split. `STR_CHARS` comes with
/// `STR_RANK` in every model today; it is listed so it stays refused alone.
const STRING_TABLE_USES: [&str; 3] = ["STR_RANK.get(", "strSplit(", "STR_CHARS.get("];

pub fn render(out: &Output, opts: &Options) -> Result<LeanOut, String> {
    if let Some(u) = STRING_TABLE_USES.iter().find(|u| out.text.contains(*u)) {
        return Err(format!(
            "the model orders or splits text through its table of literal strings ({}), which Lean \
             would read as fixed for every set of parties; lfaudit lean does not state theorems over it",
            u.trim_end_matches('(')
        ));
    }
    let (action, lit) = pick_action(&out.text, &opts.choice)?;
    if lit.starts_with("create ") {
        return Err(format!("{lit} is a create, not a choice"));
    }
    let tmpl = out
        .templates
        .iter()
        .filter(|t| action.starts_with(&format!("{}_", t.name)))
        .max_by_key(|t| t.name.len())
        .ok_or_else(|| format!("no template for action {action}"))?;
    let mut notes = Vec::new();
    let is_num = |k: &FieldKind| matches!(k, FieldKind::Numeric(_) | FieldKind::Int);
    let field: Option<String> = match &opts.conserve {
        Some(f) => {
            if !out.templates.iter().any(|t| t.fields.iter().any(|(n, k)| n == f && is_num(k))) {
                return Err(format!("no template has a Numeric or Int field {f}"));
            }
            Some(f.clone())
        }
        None => {
            let nums: Vec<&String> = tmpl
                .fields
                .iter()
                .filter(|(_, k)| matches!(k, FieldKind::Numeric(_)))
                .map(|(n, _)| n)
                .collect();
            match nums.as_slice() {
                [one] => Some((*one).clone()),
                [] => {
                    notes.push(format!(
                        "template {} has no Numeric field: no conservation theorem (name a field with --conserve)",
                        tmpl.name
                    ));
                    None
                }
                _ => {
                    notes.push(format!(
                        "template {} has several Numeric fields ({}): no conservation theorem (name one with --conserve)",
                        tmpl.name,
                        nums.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")
                    ));
                    None
                }
            }
        }
    };
    if field.is_none() && opts.by.is_some() {
        return Err("--by needs a field to conserve (--conserve)".into());
    }
    // `bounded` and `approximated` name actions by their label (`Iou.Split`).
    if out.bounded.iter().any(|a| a == &lit) {
        notes.push(format!(
            "{lit} is Bounded: paths with longer lists are left out of the model, and the theorems say nothing about them"
        ));
    }
    if let Some((_, why)) = out.approximated.iter().find(|(a, _)| a == &lit) {
        notes.push(format!(
            "{lit} has approximated values (--any-value: {}); a theorem about it is about every value they could take",
            why.join("; ")
        ));
    }
    // Templates whose sum of `field` the theorems compare.
    let mut sums: Vec<(&str, FieldKind)> = Vec::new();
    for t in out.templates.iter().filter(|_| field.is_some()) {
        let field = field.as_deref().unwrap_or_default();
        if let Some((_, k)) = t.fields.iter().find(|(n, _)| n == field) {
            if matches!(k, FieldKind::Numeric(_) | FieldKind::Int) {
                sums.push((&t.name, *k));
            } else {
                notes.push(format!("{}.{field} is not a number; left out of the conservation theorems", t.name));
            }
        }
    }
    if let Some(by) = &opts.by {
        for (t, _) in &sums {
            let tf = out.templates.iter().find(|x| &x.name == t).map(|x| &x.fields);
            if !tf.is_some_and(|fs| fs.iter().any(|(n, k)| n == by && matches!(k, FieldKind::Party | FieldKind::Text))) {
                return Err(format!("template {t} has no Party or Text field {by} for --by"));
            }
        }
    }

    let (model, consts) = with_consts(&out.text);
    let module = &out.module_name;
    // Named arguments: Veil's order of the parameters is not stable.
    let params: String = consts.iter().map(|(d, _)| format!(" ({d} := c_{d})")).collect();
    let th = format!("Theory{params}");
    let st = if params.is_empty() {
        "State FieldAbstractType".to_string()
    } else {
        format!("State (FieldAbstractType{params})")
    };
    let rts = if params.is_empty() {
        "relationalTransitionSystem".to_string()
    } else {
        format!("(relationalTransitionSystem{params})")
    };

    // A field of any other type (a list, record, optional or map, but also a
    // Bool, Date, Time or contract id) is not range-checked.
    for t in &out.templates {
        for (f, k) in &t.fields {
            if *k == FieldKind::Other {
                notes.push(format!(
                    "{}.{f} is not a top-level Numeric or Int field: if it holds numbers (in a list, record, optional or map), they are not range-checked",
                    t.name
                ));
            }
        }
    }
    let field = field.unwrap_or_default();
    let mut l = String::from("import Quint\n\n");
    let _ = writeln!(
        l,
        "/-! Generated by `lfaudit lean` (#125) for {lit} in the model {module}.qnt.\n\
         Regenerate instead of editing. Each theorem is followed by `#print axioms`: a\n\
         theorem is proved when Lean accepts it on its standard axioms alone\n\
         ({}). -/\n",
        STANDARD_AXIOMS.join(", ")
    );
    if !notes.is_empty() {
        let _ = writeln!(l, "/-! Notes from `lfaudit lean`:\n{}\n-/\n", notes.iter().map(|n| format!("* {n}")).collect::<Vec<_>>().join("\n"));
    }
    l.push_str(LIBRARY);
    let _ = writeln!(l, "\nquint_module \"{module}.qnt\" (main := {module}) (declared := false)\n\n#gen_steps\n");
    l.push_str("open LfauditSums Lfaudit\n\n");
    if !consts.is_empty() {
        let vs: Vec<String> = consts.iter().map(|(d, t)| format!("{{c_{d} : {t}}}")).collect();
        let _ = writeln!(l, "-- The model's domains, as Veil's parameters: every theorem holds for every value.\nvariable {}\n", vs.join(" "));
    }

    let mut theorems = Vec::new();
    let print = |l: &mut String, name: &str| {
        let _ = writeln!(l, "#print axioms {name}\n");
    };

    // Every contract id is below nextCid: a new contract never overwrites one.
    let ids: Vec<String> = out
        .templates
        .iter()
        .map(|t| format!("(∀ k ∈ s.{}_acs, k < s.nextCid)", t.name))
        .collect();
    let ids_conj = ids.join(" ∧ ");
    let _ = writeln!(
        l,
        "/-- Every contract id is below `nextCid` in every reachable state, so a create never\n\
         overwrites a contract. -/\n\
         theorem ids_below {{th : {th}}} {{s : {st}}} (hr : {rts}.reachable th s) :\n    {ids_conj} := by\n  \
         refine reachable_induction (P := fun _ s => {ids_conj})\n    \
         (fun _ _ _ hi => ?_) (fun _ _ _ _ hP hst => ?_) th s hr\n  \
         · cases hi; simp [Quint.Map.ofList, Quint.Map.empty]\n  \
         · cases hst <;> dsimp only at * <;> grind [mem_erase]\n"
    );
    print(&mut l, "ids_below");
    theorems.push(Theorem {
        name: "ids_below".into(),
        claim: "every contract id is below nextCid in every reachable state".into(),
    });

    // The chosen action's case, then every other case is ruled out by its
    // lastAction. The guard fails if `lit` is not this constructor's literal,
    // which would make the theorem vacuous.
    let step_proof = |tactic: &str| {
        format!(
            "  cases h\n  \
             case {action} =>\n    \
             dsimp only at ha\n    \
             guard_hyp ha : \"{lit}\" = \"{lit}\"\n    \
             try dsimp only\n    \
             all_goals {tactic}\n  \
             all_goals (dsimp only at ha; exact absurd ha (by simp))\n"
        )
    };
    let hyp = format!(
        "{{th : {th}}} {{s s' : {st}}}\n    (hr : {rts}.reachable th s) (h : Step th s s') (ha : s'.lastAction = \"{lit}\")"
    );
    for (t, _) in &sums {
        let name = format!("{action}_conserves_{t}_{field}");
        let _ = writeln!(
            l,
            "/-- A step of {lit} keeps the sum of `{field}` over the `{t}` contracts. -/\n\
             theorem {name} {hyp} :\n    \
             S s'.{t}_acs (fun c => c.{field}) = S s.{t}_acs (fun c => c.{field}) := by\n  \
             have hinv := ids_below hr\n{}",
            step_proof("grind [S_put, S_erase, mem_erase]")
        );
        print(&mut l, &name);
        theorems.push(Theorem { name, claim: format!("{lit} keeps the total {t}.{field}") });
        if let Some(by) = &opts.by {
            let name = format!("{action}_conserves_{t}_{field}_by_{by}");
            let _ = writeln!(
                l,
                "/-- A step of {lit} keeps the sum of `{field}` over the `{t}` contracts of each `{by}`. -/\n\
                 theorem {name} {hyp} (x : String) :\n    \
                 S s'.{t}_acs (fun c => if c.{by} = x then c.{field} else 0) =\n      \
                 S s.{t}_acs (fun c => if c.{by} = x then c.{field} else 0) := by\n  \
                 have hinv := ids_below hr\n{}",
                step_proof("grind [S_put, S_erase, mem_erase]")
            );
            print(&mut l, &name);
            theorems.push(Theorem { name, claim: format!("{lit} keeps {t}.{field} per {by}") });
        }
    }

    // Stored numbers stay in their Daml type's range.
    let mut conds: Vec<String> = Vec::new();
    let mut ranged: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for t in &out.templates {
        let fs: Vec<String> = t
            .fields
            .iter()
            .filter_map(|(f, k)| {
                range(*k, &format!("(Quint.Map.get s.{}_acs k).{f}", t.name)).map(|r| {
                    ranged.entry(&t.name).or_default().push(f);
                    format!("({r})")
                })
            })
            .collect();
        if !fs.is_empty() {
            conds.push(format!("(∀ k ∈ s.{}_acs, {})", t.name, fs.join(" ∧ ")));
        }
    }
    if !conds.is_empty() {
        let _ = writeln!(
            l,
            "/-- Every top-level Numeric and Int field of every contract is within its Daml\n\
             type's range (`Numeric n`: at most 38 digits, stored at scale 10; Int64). -/\n\
             def inRange (s : {st}) : Prop :=\n  {}\n",
            conds.join(" ∧\n  ")
        );
        let name = format!("{action}_in_range");
        let _ = writeln!(
            l,
            "/-- A step of {lit} from a state whose stored numbers are in range stores only\n\
             numbers in range. -/\n\
             theorem {name} {{th : {th}}} {{s s' : {st}}}\n    \
             (hin : inRange s) (h : Step th s s') (ha : s'.lastAction = \"{lit}\") : inRange s' := by\n  \
             unfold inRange at *\n{}",
            step_proof("grind [mem_erase]")
        );
        print(&mut l, &name);
        let what: Vec<String> = ranged.iter().map(|(t, fs)| format!("{t}.{}", fs.join("/"))).collect();
        theorems.push(Theorem {
            name,
            claim: format!("{lit} keeps stored top-level numbers ({}) in range", what.join(", ")),
        });
    }
    let _ = writeln!(l, "end {module}");

    Ok(LeanOut {
        action,
        model_file: format!("{module}.qnt"),
        model,
        lean: l,
        theorems,
        notes,
    })
}

/// One message from `lean --json`.
#[derive(Clone, Debug, PartialEq)]
pub struct LeanMessage {
    /// 1-based line and 0-based column where the message is anchored.
    pub line: usize,
    pub column: usize,
    /// `information`, `warning` or `error`.
    pub severity: String,
    pub data: String,
}

/// The messages of `lean --json`'s output, one JSON object per line; any
/// other line (from `lake`) is left out.
pub fn messages(output: &str) -> Vec<LeanMessage> {
    output
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| {
            Some(LeanMessage {
                line: v["pos"]["line"].as_u64()? as usize,
                column: v["pos"]["column"].as_u64()? as usize,
                severity: v["severity"].as_str()?.to_string(),
                data: v["data"].as_str()?.to_string(),
            })
        })
        .collect()
}

/// Lean's messages as text, as `lean` without `--json` would print them,
/// each led by `file`, the path of the file Lean checked.
pub fn render_messages(file: &str, output: &str) -> String {
    let mut out = String::new();
    for m in messages(output) {
        let _ = writeln!(out, "{file}:{}:{}: {}: {}", m.line, m.column, m.severity, m.data);
    }
    out
}

/// The 1-based line of `#print axioms <name>` in `lean`: a whole line,
/// written once.
pub fn print_line(lean: &str, name: &str) -> Option<usize> {
    let want = format!("#print axioms {name}");
    let mut hits = lean.lines().enumerate().filter(|(_, l)| *l == want).map(|(i, _)| i + 1);
    match (hits.next(), hits.next()) {
        (Some(n), None) => Some(n),
        _ => None,
    }
}

/// Whether each theorem is proved, from Lean's `--json` output for the file
/// `lean`: proved when the one message anchored at the start of the
/// theorem's own `#print axioms` line lists only Lean's standard axioms. A
/// theorem whose proof failed or used `sorry` depends on `sorryAx`, and one
/// whose statement failed is unknown to `#print axioms`; both are open.
/// Text elsewhere in the output, such as an error that repeats a string of
/// the model, or a second message at that line, never makes one proved.
pub fn verdicts(module: &str, lean: &str, output: &str, theorems: &[Theorem]) -> Vec<(String, bool)> {
    let msgs = messages(output);
    theorems
        .iter()
        .map(|t| {
            let proved = print_line(lean, &t.name).is_some_and(|line| {
                let at: Vec<&LeanMessage> = msgs.iter().filter(|m| m.line == line).collect();
                match at.as_slice() {
                    [m] if m.column == 0 && m.severity == "information" => axioms_ok(module, &t.name, &m.data),
                    _ => false,
                }
            });
            (t.name.clone(), proved)
        })
        .collect()
}

/// Whether `#print axioms`' message for `name` lists only standard axioms.
fn axioms_ok(module: &str, name: &str, data: &str) -> bool {
    // Lean wraps a long list over several lines.
    let flat = data.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat == format!("'{module}.{name}' does not depend on any axioms") {
        return true;
    }
    let head = format!("'{module}.{name}' depends on axioms: [");
    flat.strip_prefix(&head)
        .and_then(|rest| rest.strip_suffix(']'))
        .is_some_and(|list| list.split(',').map(str::trim).all(|a| STANDARD_AXIOMS.contains(&a)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn th(n: &str) -> Theorem {
        Theorem { name: n.into(), claim: String::new() }
    }

    fn msg(line: usize, sev: &str, data: &str) -> String {
        serde_json::json!({"pos": {"line": line, "column": 0}, "severity": sev, "data": data}).to_string() + "\n"
    }

    const FILE: &str = "theorem a : P := by\n  grind\n\n#print axioms a\n\ntheorem b : Q := by\n  grind\n\n#print axioms b\n";

    #[test]
    fn a_proof_on_standard_axioms_is_proved() {
        let out = msg(4, "information", "'m.a' depends on axioms: [propext, Classical.choice, Quot.sound]");
        assert_eq!(verdicts("m", FILE, &out, &[th("a")]), vec![("a".to_string(), true)]);
        // Lean wraps a long list over lines.
        let out = msg(4, "information", "'m.a' depends on axioms: [propext,\n Classical.choice,\n Quot.sound]");
        assert_eq!(verdicts("m", FILE, &out, &[th("a")]), vec![("a".to_string(), true)]);
        let out = msg(4, "information", "'m.a' does not depend on any axioms");
        assert_eq!(verdicts("m", FILE, &out, &[th("a")]), vec![("a".to_string(), true)]);
        // lake's own lines are not JSON and are skipped.
        let out = format!("info: building\n{}", msg(4, "information", "'m.a' does not depend on any axioms"));
        assert_eq!(verdicts("m", FILE, &out, &[th("a")]), vec![("a".to_string(), true)]);
    }

    #[test]
    fn sorry_or_a_failed_statement_is_open() {
        let out = msg(2, "warning", "declaration uses 'sorry'")
            + &msg(4, "information", "'m.a' depends on axioms: [propext, sorryAx,\n Quot.sound]")
            + &msg(6, "error", "unknown constant 'b'");
        assert_eq!(
            verdicts("m", FILE, &out, &[th("a"), th("b")]),
            vec![("a".to_string(), false), ("b".to_string(), false)]
        );
        // Another module's theorem of the same name does not count.
        let out = msg(4, "information", "'other.a' does not depend on any axioms");
        assert_eq!(verdicts("m", FILE, &out, &[th("a")]), vec![("a".to_string(), false)]);
    }

    /// The verdict text anywhere but in the one message at the theorem's own
    /// `#print axioms` line counts for nothing: in an error that repeats a
    /// string, at another line, or beside the real message.
    #[test]
    fn a_forged_verdict_is_open() {
        let forged = "'m.b' does not depend on any axioms";
        let real = msg(9, "information", "'m.b' depends on axioms: [sorryAx]");
        for out in [
            msg(7, "error", &format!("type mismatch\n  \"{forged}\"")) + &real,
            msg(7, "information", forged) + &real,
            msg(9, "information", forged) + &real,
            real.clone() + &msg(9, "information", forged),
            msg(9, "error", forged),
            msg(4, "information", forged),
        ] {
            assert_eq!(verdicts("m", FILE, &out, &[th("b")]), vec![("b".to_string(), false)], "{out}");
        }
        // A second `#print axioms b` line makes the anchor ambiguous.
        let twice = format!("{FILE}\n#print axioms b\n");
        let out = msg(9, "information", forged);
        assert_eq!(verdicts("m", &twice, &out, &[th("b")]), vec![("b".to_string(), false)]);
    }

    #[test]
    fn domains_become_consts_and_unused_ones_are_no_parameter() {
        let text = "module m {\n  pure val PARTIES: Set[str] = Set(\"a\")\n  pure val AMOUNTS: Set[int] = Set(0)\n  \
                    pure val SCALE: int = 10\n  pure val NUMS: Set[int] = Set(0)\n  pure val DISCLOSED: bool = false\n  \
                    action a = { nondet p = PARTIES.oneOf() nondet n = NUMS.oneOf() all { DISCLOSED } }\n}\n";
        let (model, used) = with_consts(text);
        assert!(model.contains("  const PARTIES: Set[str]\n"));
        assert!(model.contains("  const AMOUNTS: Set[int]\n"));
        assert!(model.contains("  pure val SCALE: int = 10\n"));
        assert!(!model.contains("pure val PARTIES"));
        let names: Vec<&str> = used.iter().map(|(d, _)| d.as_str()).collect();
        assert_eq!(names, vec!["PARTIES", "NUMS", "DISCLOSED"]);
    }

    /// The guard in each step proof names the literal that `lastAction`
    /// takes; it has to be the one the model's action sets, or every
    /// theorem about the action would hold vacuously.
    #[test]
    fn each_action_sets_one_literal_named_after_it() {
        let text = include_str!("../samples/quint/dar_audit_sample.qnt");
        let acts = action_names(text);
        let split = acts.iter().find(|(n, _)| n == "Iou_Split").expect("Iou_Split");
        assert_eq!(split.1, vec!["Iou.Split".to_string()]);
        let mut seen = 0;
        for (name, lits) in &acts {
            if name == "init" || name == "step" {
                continue;
            }
            assert_eq!(lits.len(), 1, "{name}: {lits:?}");
            assert_eq!(lits[0].replace(['.', ' '], "_"), *name);
            seen += 1;
        }
        assert!(seen >= 10, "{seen} actions");
    }

    #[test]
    fn an_action_with_two_literals_is_refused() {
        let text = "  action a = all {\n    lastAction' = \"A.x\",\n  }\n  action b = any {\n    \
                    all { lastAction' = \"B.x\" },\n    all { lastAction' = \"B.y\" },\n  }\n";
        assert_eq!(pick_action(text, "A.x").unwrap(), ("a".to_string(), "A.x".to_string()));
        assert_eq!(pick_action(text, "B.y").unwrap_err(), "action b does not set lastAction to one literal");
        assert!(pick_action(text, "C.x").unwrap_err().starts_with("no action C.x"));
    }

    #[test]
    fn numeric_ranges_follow_the_scale() {
        assert_eq!(range(FieldKind::Numeric(10), "v").unwrap(), "-(10:Int)^38 < v ∧ v < (10:Int)^38");
        assert_eq!(range(FieldKind::Numeric(0), "v").unwrap(), "-(10:Int)^48 < v ∧ v < (10:Int)^48");
        assert_eq!(range(FieldKind::Numeric(37), "v").unwrap(), "-(10:Int)^11 < v ∧ v < (10:Int)^11");
        assert!(range(FieldKind::Numeric(38), "v").is_none());
        assert_eq!(
            range(FieldKind::Int, "v").unwrap(),
            "-9223372036854775808 ≤ v ∧ v ≤ 9223372036854775807"
        );
        assert!(range(FieldKind::Party, "v").is_none());
    }
}
