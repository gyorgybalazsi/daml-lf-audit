//! `lfaudit plain-lean` (#138): every sample DAR's translation type-checks with plain
//! Lean 4.35, and the translation's choices (opaque values, partial definitions, failing
//! updates) show in its output. The Lean checks run when LEAN names Lean's binary
//! (`just test` sets it when Lean is installed); they are skipped otherwise.

use daml_lf_audit::plain_lean::{translate, translate_hiding};
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Every DAR under samples/, sorted.
fn sample_dars() -> Vec<PathBuf> {
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "dar") {
                out.push(p);
            }
        }
    }
    let mut v = Vec::new();
    walk(&root().join("samples"), &mut v);
    v.sort();
    v
}

fn sample(rel: &str) -> PathBuf {
    root().join("samples").join(rel)
}

/// A fresh scratch directory for this test.
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lfaudit-plain-lean-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Lean's output for `file`, which is empty when the file type-checks without a warning.
fn lean(bin: &str, file: &Path) -> String {
    let out = Command::new(bin).arg(file).output().expect("run lean");
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() && text.is_empty() {
        return format!("lean exited with {}", out.status);
    }
    text
}

#[test]
fn every_sample_type_checks() {
    let dars = sample_dars();
    assert!(dars.len() >= 26, "found only {} sample DARs", dars.len());
    let dir = scratch("all");
    let mut files = Vec::new();
    for (i, d) in dars.iter().enumerate() {
        let (text, r) = translate(d).unwrap_or_else(|e| panic!("{}: {e:#}", d.display()));
        assert!(r.reached > 0, "{}: nothing reached", d.display());
        let f = dir.join(format!("{i:02}-{}.lean", d.file_stem().unwrap().to_string_lossy()));
        std::fs::write(&f, text).unwrap();
        files.push(f);
    }
    let Ok(bin) = std::env::var("LEAN") else {
        eprintln!("LEAN not set; skipping the Lean check of {} files", files.len());
        return;
    };
    // Four at a time: the largest file takes Lean about a minute.
    let failures: Vec<String> = std::thread::scope(|s| {
        let chunks: Vec<Vec<PathBuf>> = (0..4).map(|k| files.iter().skip(k).step_by(4).cloned().collect()).collect();
        let hs: Vec<_> = chunks
            .into_iter()
            .map(|c| {
                let bin = bin.clone();
                s.spawn(move || c.iter().filter_map(|f| {
                    let o = lean(&bin, f);
                    (!o.is_empty()).then(|| format!("{}:\n{}", f.display(), o.lines().take(8).collect::<Vec<_>>().join("\n")))
                }).collect::<Vec<_>>())
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    assert!(failures.is_empty(), "{} of {} files do not type-check:\n{}", failures.len(), files.len(), failures.join("\n\n"));
    eprintln!("{} files type-check", files.len());
}

/// A builtin the prelude lacks becomes `LF.unsupported`, counted, never an unknown name,
/// and the file still type-checks.
#[test]
fn a_missing_builtin_becomes_unsupported() {
    let dar = sample("text/lfaudit-text-1.0.0.dar");
    let (plain, r0) = translate(&dar).unwrap();
    assert!(plain.contains("LF.EXPLODE_TEXT"), "the text fixture no longer uses EXPLODE_TEXT");
    assert!(!r0.unsupported.contains_key("builtin EXPLODE_TEXT"));
    assert!(plain.contains("(LF.LESS_EQ"), "the text fixture no longer applies LESS_EQ");
    // EXPLODE_TEXT is used bare there (`explode = EXPLODE_TEXT`), LESS_EQ applied.
    let (text, r) = translate_hiding(&dar, &["EXPLODE_TEXT", "LESS_EQ"]).unwrap();
    let body = &text[text.find("end LF").unwrap()..];
    for b in ["EXPLODE_TEXT", "LESS_EQ"] {
        assert!(!body.contains(&format!("LF.{b}")), "hidden builtin {b} is still named");
        let n = r.unsupported.get(&format!("builtin {b}")).copied().unwrap_or(0);
        assert!(n > 0, "{b} not counted: {:?}", r.unsupported);
        assert_eq!(body.matches(&format!("LF.unsupported \"builtin {b} #")).count(), n);
    }
    // An application's opaque value takes the application's free variables; only a bare
    // use takes `()`.
    // For each use of builtin `b`: does it take no arguments (`()`)?
    let bare = |b: &str| -> Vec<bool> {
        body.match_indices(&format!("(LF.unsupported \"builtin {b} #"))
            .map(|(i, _)| {
                let rest = &body[i + 17..];
                rest[rest.find('"').unwrap() + 1..].starts_with(" ()")
            })
            .collect()
    };
    assert!(bare("EXPLODE_TEXT").iter().all(|x| *x));
    assert!(bare("LESS_EQ").iter().all(|x| !*x));
    // Each construct has a label of its own.
    let mut labels: Vec<&str> = body.match_indices("(LF.unsupported \"").map(|(i, _)| body[i + 17..].split('"').next().unwrap()).collect();
    let all = labels.len();
    labels.sort();
    labels.dedup();
    assert_eq!(labels.len(), all, "two constructs share a label");
    let Ok(bin) = std::env::var("LEAN") else {
        eprintln!("LEAN not set; skipping");
        return;
    };
    let f = scratch("hidden").join("text.lean");
    std::fs::write(&f, &text).unwrap();
    let o = lean(&bin, &f);
    assert!(o.is_empty(), "{o}");
}

/// Unsupported constructs are opaque functions of their free variables, and counted.
#[test]
fn unsupported_constructs_take_their_arguments() {
    let (text, r) = translate(&sample("keys/lfaudit-keys-1.0.0.dar")).unwrap();
    assert!(r.unsupported.get("contract keys").copied().unwrap_or(0) > 0, "{:?}", r.unsupported);
    let (text2, r2) = translate(&sample("iface/lfaudit-iface-1.0.0.dar")).unwrap();
    assert!(r2.unsupported.get("interfaces").copied().unwrap_or(0) > 0, "{:?}", r2.unsupported);
    for t in [&text, &text2] {
        let body = &t[t.find("end LF").unwrap()..];
        assert!(body.contains("(LF.unsupported \""));
        // An interface update on a contract id takes at least that id.
        for (i, _) in body.match_indices("(LF.unsupported \"interface updates #") {
            let rest = &body[i + 17..];
            let args = &rest[rest.find('"').unwrap() + 1..];
            assert!(!args.starts_with(" ()"), "interface update with no arguments");
        }
    }
}

/// A dictionary method cut from a cycle is an opaque value, not the field's aborting
/// default (which, for an update method, would always fail).
#[test]
fn cut_methods_are_opaque() {
    let (text, r) = translate(&sample("payout/lfaudit-payout-1.0.0.dar")).unwrap();
    let n = r.unsupported.get("dictionary method cut from a cycle").copied().unwrap_or(0);
    assert!(n > 0, "{:?}", r.unsupported);
    assert_eq!(text.matches("(LF.unsupported \"dictionary method cut from a cycle #").count(), n);
}

/// payout's recursive `total` and `payOut` stay `def`s (their equations are what #139's
/// proofs unfold); non-structural recursion, such as `foldBalanced1`, becomes `partial def`.
#[test]
fn termination_guess() {
    let (text, r) = translate(&sample("payout/lfaudit-payout-1.0.0.dar")).unwrap();
    for f in ["«Payout:total»", "«Payout:payOut»"] {
        assert!(text.contains(&format!("\ndef {f} :")), "{f} is not a def");
    }
    assert!(!r.emitted.contains_key("partial (no termination proof)"), "{:?}", r.emitted);
    let (text, r) = translate(&sample("sorting/lfaudit-sorting-1.0.0.dar")).unwrap();
    assert!(text.contains("\npartial def «DA.List:foldBalanced1» :"));
    assert!(r.emitted.get("partial (no termination proof)").copied().unwrap_or(0) > 0);
}

/// A pure `error` in an update fails the update (implode's Boom with `flag` set), and the
/// other branch goes on to the create. Lean proves both by `rfl`, so the translation must make the
/// failure definitional.
#[test]
fn a_pure_error_fails_the_update() {
    let (text, _) = translate(&sample("implode/lfaudit-implode-1.0.0.dar")).unwrap();
    assert!(text.contains("LF.ufail \"error\""), "the error is not lifted");
    let Ok(bin) = std::env::var("LEAN") else {
        eprintln!("LEAN not set; skipping");
        return;
    };
    let f = scratch("boom").join("implode.lean");
    let theorems = r#"
theorem boom_fails (c : LF.ContractId «Implode:Desk») (t : «Implode:Desk») (l : LF.Ledger Contract) :
    «body:Implode:Desk.Boom» c t { flag := true } l = .error "error" := rfl
theorem boom_creates (c : LF.ContractId «Implode:Desk») (t : «Implode:Desk») (l : LF.Ledger Contract) :
    «body:Implode:Desk.Boom» c t { flag := false } l
      = «Implode:$$sc_Desk_7» { clerk := t.clerk, tag := "ok", list := "", n := 0 } l := rfl
"#;
    std::fs::write(&f, format!("{text}\n{theorems}")).unwrap();
    let o = lean(&bin, &f);
    assert!(o.is_empty(), "{o}");
}

/// The ledger behaves as Daml's: payout's consuming `Give` archives the pool and creates
/// the Iou, a second `Give` on the same pool fails, a fetch at the wrong template fails, and
/// a create whose `ensure` is false fails. Lean proves each by `rfl` on a concrete ledger,
/// so a translation in which every choice fails, or none archives, does not pass.
#[test]
fn the_ledger_behaves_as_daml() {
    let (text, _) = translate(&sample("payout/lfaudit-payout-1.0.0.dar")).unwrap();
    let Ok(bin) = std::env::var("LEAN") else {
        eprintln!("LEAN not set; skipping");
        return;
    };
    let f = scratch("ledger").join("payout.lean");
    let theorems = r#"
def pool : «Payout:Pool» := { issuer := "A", amount := 5, shares := [] }
def l0 : LF.Ledger Contract := { nextCid := 1, acs := [(0, Contract.Pool pool)] }
def l1 : LF.Ledger Contract := { nextCid := 2, acs := [(1, Contract.Iou { issuer := "A", owner := "B", amount := 5 })] }
theorem give_ok : «exercise:Payout:Pool.Give» 0 { to := "B" } l0 = .ok (1, l1) := rfl
theorem give_twice_fails : «exercise:Payout:Pool.Give» 0 { to := "C" } l1 = .error "fetch" := rfl
theorem fetch_wrong_template : «fetch:Payout:Iou» 0 l0 = .error "fetch" := rfl
theorem create_needs_ensure : «create:Payout:Pool» { pool with amount := 0 } l0 = .error "precondition" := rfl
theorem archive_ok : «exercise:Payout:Pool.Archive» 0 {} l0 = .ok ((), { l0 with acs := [] }) := rfl
"#;
    std::fs::write(&f, format!("{text}\n{theorems}")).unwrap();
    let o = lean(&bin, &f);
    assert!(o.is_empty(), "{o}");
}

/// `error` at a pure type is an opaque value that depends on its message: Lean cannot
/// show that two errors are equal, which constructor a variant's error has, or what a
/// record's error holds. Each of the three examples must fail.
#[test]
fn error_values_are_opaque() {
    let (text, _) = translate(&sample("payout/lfaudit-payout-1.0.0.dar")).unwrap();
    let Ok(bin) = std::env::var("LEAN") else {
        eprintln!("LEAN not set; skipping");
        return;
    };
    for (i, ex) in [
        "example : (LF.ERROR Int \"a\") = (LF.ERROR Int \"b\") := rfl",
        "example : ∃ r, (LF.ERROR «Payout:Plan» \"x\") = «Payout:Plan».Pay r := ⟨_, rfl⟩",
        "example : (LF.ERROR «Payout:Iou» \"x\").amount = LF.Abort.abort := rfl",
    ]
    .iter()
    .enumerate()
    {
        let f = scratch(&format!("opaque{i}")).join("payout.lean");
        std::fs::write(&f, format!("{text}\n{ex}\n")).unwrap();
        let o = lean(&bin, &f);
        assert!(o.contains("error"), "Lean proves `{ex}`");
    }
}

/// The builtins the book calls exact compute as Daml-LF's: TextMap keys in order, Int64
/// division and remainder truncated, Numeric to Int64 truncated, text by code points.
#[test]
fn builtins_compute_as_daml() {
    let (text, _) = translate(&sample("payout/lfaudit-payout-1.0.0.dar")).unwrap();
    let Ok(bin) = std::env::var("LEAN") else {
        eprintln!("LEAN not set; skipping");
        return;
    };
    let f = scratch("builtins").join("payout.lean");
    let examples = r#"
example : LF.TEXTMAP_INSERT Int "a" 1 (LF.TEXTMAP_INSERT Int "b" 2 (LF.TEXTMAP_EMPTY Int)) = [("a", 1), ("b", 2)] := by decide
example : LF.TEXTMAP_INSERT Int "b" 3 [("a", 1), ("b", 2)] = [("a", 1), ("b", 3)] := by decide
example : LF.TEXTMAP_LOOKUP Int "b" [("a", 1), ("b", 2)] = some 2 := by decide
example : LF.TEXTMAP_DELETE Int "a" [("a", 1), ("b", 2)] = [("b", 2)] := by decide
example : LF.DIV_INT64 (-7) 2 = -3 := by decide
example : LF.MOD_INT64 (-7) 2 = -1 := by decide
example : LF.NUMERIC_TO_INT64 10 (-15000000000) = -1 := by decide
example : LF.INT64_TO_NUMERIC 10 0 3 = 30000000000 := by decide
example : LF.EXPLODE_TEXT "ab" = ["a", "b"] := by decide
example : LF.IMPLODE_TEXT ["a", "b"] = "ab" := by decide
example : LF.LESS String "Z" "a" = true := by decide
example : LF.APPEND_TEXT "a" "b" = "ab" := by decide
example : LF.EQUAL_LIST Int (fun a b => a == b) [1, 2] [1, 2] = true := by decide
"#;
    std::fs::write(&f, format!("{text}\n{examples}")).unwrap();
    let o = lean(&bin, &f);
    assert!(o.is_empty(), "{o}");
}

/// Daml orders contract ids by their bytes: an order on a type that holds one is opaque,
/// never Lean's order of `Nat`, which is the order of creation.
#[test]
fn contract_id_order_is_opaque() {
    let (text, _) = translate(&sample("sorting/lfaudit-sorting-1.0.0.dar")).unwrap();
    assert!(text.contains("_OPAQUE (LF.ContractId"), "the sorting fixture compares no contract ids");
    for b in ["LESS", "LESS_EQ", "GREATER", "GREATER_EQ"] {
        assert!(!text.contains(&format!("(LF.{b} (LF.ContractId")), "{b} at a contract id uses Nat's order");
    }
}

/// The command writes the file and prints the report as JSON, with the total of the
/// unsupported constructs.
#[test]
fn the_command_writes_the_file_and_the_report() {
    let out = scratch("cli").join("payout.lean");
    let o = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .args(["plain-lean", sample("payout/lfaudit-payout-1.0.0.dar").to_str().unwrap(), "-o", out.to_str().unwrap(), "--json"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let j: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let (text, r) = translate(&sample("payout/lfaudit-payout-1.0.0.dar")).unwrap();
    assert_eq!(std::fs::read_to_string(&out).unwrap(), text);
    assert_eq!(j["reached"], r.reached);
    assert_eq!(j["unsupported_total"], r.unsupported.values().sum::<usize>());
    assert!(j["unsupported_total"].as_u64().unwrap() > 0);
}

/// The output does not depend on the order of hash maps: Splice's wallet once resolved
/// a struct type to either of two synonyms from run to run. Two translations in one
/// process use different hash seeds.
#[test]
fn the_output_is_deterministic() {
    for rel in ["sorting/lfaudit-sorting-1.0.0.dar", "recursive/lfaudit-recursive-1.0.0.dar", "iface/lfaudit-iface-1.0.0.dar"] {
        let a = translate(&sample(rel)).unwrap().0;
        for _ in 0..3 {
            assert!(translate(&sample(rel)).unwrap().0 == a, "{rel}: two translations differ");
        }
    }
}
