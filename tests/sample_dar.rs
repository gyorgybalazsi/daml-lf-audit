//! End-to-end checks against the sample DAR built with Daml SDK 3.7.1 and
//! the `damlc inspect` output captured on the same machine
//! (see samples/sdk-3.7.1/).

use daml_lf_audit::archive::load_dalf;
use daml_lf_audit::dar::read_dar;
use daml_lf_audit::proto::daml_lf::{archive_payload, Archive, ArchivePayload};
use prost::Message;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}
fn sample_dar() -> PathBuf {
    root().join("samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar")
}
fn run(args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8(out.stdout).unwrap(),
    )
}
/// damlc's pretty printer (HughesPJ) and ours (Wadler) break lines
/// differently, so compare whitespace-separated tokens.
fn tokens(s: &str) -> Vec<&str> {
    s.split_whitespace().collect()
}

fn assert_same_as_damlc(dar: &Path, detail: &str, expected: &Path) {
    let (_, ours) = run(&["inspect", "--detail", detail, dar.to_str().unwrap()]);
    let theirs = std::fs::read_to_string(expected).unwrap();
    let (a, b) = (tokens(&theirs), tokens(&ours));
    if let Some(i) = a.iter().zip(&b).position(|(x, y)| x != y) {
        panic!(
            "first difference at token {i}:\n damlc: {}\n ours:  {}",
            a[i.saturating_sub(10)..(i + 10).min(a.len())].join(" "),
            b[i.saturating_sub(10)..(i + 10).min(b.len())].join(" ")
        );
    }
    assert_eq!(a.len(), b.len(), "token count differs");
}

#[test]
fn inspect_matches_damlc_detail_0() {
    assert_same_as_damlc(
        &sample_dar(),
        "0",
        &root().join("samples/sdk-3.7.1/damlc-output/inspect-main.txt"),
    );
}

#[test]
fn inspect_matches_damlc_detail_1_with_locations() {
    assert_same_as_damlc(
        &sample_dar(),
        "1",
        &root().join("samples/sdk-3.7.1/damlc-output/inspect-main-detail1.txt"),
    );
}

#[test]
fn inspect_matches_damlc_for_lf_2_dev() {
    assert_same_as_damlc(
        &root().join("samples/sdk-3.7.1/dev/dar-audit-sample-1.0.0.dar"),
        "0",
        &root().join("samples/sdk-3.7.1/dev/damlc-inspect.txt"),
    );
}

/// `damlc inspect --json` does not print a decoded AST: it prints the
/// ArchivePayload with the package as opaque base64 bytes. Check they are
/// exactly the bytes we decode.
#[test]
fn damlc_json_is_just_the_archive_payload() {
    use base64::Engine;
    let dar = read_dar(&sample_dar()).unwrap();
    let main = dar.main_dalf().unwrap().to_string();
    let archive = Archive::decode(dar.dalfs[&main].as_slice()).unwrap();
    let payload = ArchivePayload::decode(archive.payload.as_slice()).unwrap();
    let Some(archive_payload::Sum::DamlLf2(pkg_bytes)) = payload.sum else {
        panic!("not LF2")
    };

    let json: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(root().join("samples/sdk-3.7.1/damlc-output/inspect-main.json"))
            .unwrap(),
    )
    .unwrap();
    let b64 = json["Sum"]["daml_lf_2"].as_str().unwrap();
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap(),
        pkg_bytes
    );
    assert_eq!(json["minor"], "3");
}

#[test]
fn package_id_is_sha256_of_payload() {
    let dar = read_dar(&sample_dar()).unwrap();
    for (name, bytes) in &dar.dalfs {
        let p = load_dalf(name, bytes).unwrap();
        assert!(p.hash_ok(), "{name}");
        assert!(
            name.contains(&p.id),
            "file name {name} carries the package id {}",
            p.id
        );
    }
}

fn findings(dar: &Path) -> Vec<(String, String)> {
    let (_, out) = run(&["check", "--json", dar.to_str().unwrap()]);
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    v["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            (
                f["rule"].as_str().unwrap().to_string(),
                f["subject"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn audit_finds_every_planted_bug_and_nothing_in_iou() {
    let mut got = findings(&sample_dar());
    got.sort();
    let s = |a: &str, b: &str| (a.to_string(), b.to_string());
    let mut want = vec![
        s("caller-supplied-contract-id", "Bank.Sloppy:SloppyIou/Merge"),
        s("dangerous-builtin", "Bank.Sloppy:SloppyIou/Reassign"), // TEXT_TO_PARTY
        s("dangerous-builtin", "Bank.Sloppy:SloppyIou/Reassign"), // TRACE
        s("flexible-controller", "Bank.Sloppy:SloppyIou/Redeem"),
        s("interface-choice", "Bank.Asset:Asset/GiveAway"),
        s("missing-ensure", "Bank.Sloppy:SloppyIou"),
        s("nonconsuming-create", "Bank.Sloppy:SloppyIou/Duplicate"),
    ];
    want.sort();
    assert_eq!(got, want);
}

#[test]
fn audit_fail_on_sets_exit_code() {
    let (code, _) = run(&["check", "--fail-on", "high", sample_dar().to_str().unwrap()]);
    assert_eq!(code, 1);
    let (code, _) = run(&[
        "check",
        "--fail-on",
        "critical",
        sample_dar().to_str().unwrap(),
    ]);
    assert_eq!(code, 0);
}

#[test]
fn dev_lf_build_is_flagged() {
    let got = findings(&root().join("samples/sdk-3.7.1/dev/dar-audit-sample-1.0.0.dar"));
    assert!(got
        .iter()
        .any(|(r, s)| r == "dev-lf-version" && s.contains("dar-audit-sample")));
}

/// Changing one byte of a compiled package (here: a text literal) still
/// decodes fine, but the package id no longer matches the content.
#[test]
fn tampered_dalf_is_detected() {
    let src = std::fs::File::open(sample_dar()).unwrap();
    let mut zin = zip::ZipArchive::new(src).unwrap();
    let main = read_dar(&sample_dar())
        .unwrap()
        .main_dalf()
        .unwrap()
        .to_string();
    let tmp = std::env::temp_dir().join(format!("tampered-{}.dar", std::process::id()));
    {
        let mut zout = zip::ZipWriter::new(std::fs::File::create(&tmp).unwrap());
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for i in 0..zin.len() {
            let mut f = zin.by_index(i).unwrap();
            let mut buf = Vec::new();
            f.read_to_end(&mut buf).unwrap();
            if f.name() == main {
                let needle = b"split amount too large";
                let pos = buf
                    .windows(needle.len())
                    .position(|w| w == needle)
                    .expect("literal present");
                buf[pos] = b'S';
            }
            zout.start_file(f.name(), opts).unwrap();
            zout.write_all(&buf).unwrap();
        }
        zout.finish().unwrap();
    }
    let got = findings(&tmp);
    std::fs::remove_file(&tmp).ok();
    assert!(
        got.iter()
            .any(|(r, s)| r == "package-hash-mismatch" && s.contains("dar-audit-sample")),
        "{got:?}"
    );
}

/// The whole daml-stdlib package (~110k tokens of output) prints exactly
/// like damlc's, which exercises almost every expression form.
#[test]
fn inspect_matches_damlc_for_daml_stdlib() {
    use flate2::read::GzDecoder;
    let mut theirs = String::new();
    GzDecoder::new(
        std::fs::File::open(root().join("samples/sdk-3.7.1/damlc-output/inspect-stdlib.txt.gz"))
            .unwrap(),
    )
    .read_to_string(&mut theirs)
    .unwrap();
    let (_, ours) = run(&[
        "inspect",
        "--package",
        "daml-stdlib",
        sample_dar().to_str().unwrap(),
    ]);
    let (a, b) = (tokens(&theirs), tokens(&ours));
    assert_eq!(a.len(), b.len());
    if let Some(i) = a.iter().zip(&b).position(|(x, y)| x != y) {
        panic!("first difference at token {i}: {} vs {}", a[i], b[i]);
    }
}

/// Pull one `action <name> = { ... }` block out of a generated module.
fn action_block<'a>(qnt: &'a str, name: &str) -> &'a str {
    let start = qnt
        .find(&format!("action {name} = "))
        .unwrap_or_else(|| panic!("no action {name}"));
    let end = qnt[start..].find("\n  }\n").unwrap() + start;
    &qnt[start..end]
}

#[test]
fn quint_model_is_derived_from_the_compiled_choices() {
    let (code, qnt) = run(&["quint", sample_dar().to_str().unwrap()]);
    assert_eq!(code, 0);
    // The checked-in model is what the generator produces.
    let saved = std::fs::read_to_string(root().join("samples/quint/dar_audit_sample.qnt")).unwrap();
    assert_eq!(
        qnt, saved,
        "samples/quint/dar_audit_sample.qnt is stale: run `just quint`"
    );

    for a in [
        "create_Iou",
        "create_SloppyIou",
        "Iou_Transfer",
        "Iou_Split",
        "Iou_Archive",
        "SloppyIou_Duplicate",
        "SloppyIou_Redeem",
        "SloppyIou_Merge",
        "SloppyIou_Reassign",
    ] {
        assert!(
            qnt.contains(&format!("    {a},\n")),
            "{a} missing from step"
        );
    }
    // Iou's `ensure amount > 0` guards every Iou create; SloppyIou has none.
    assert!(action_block(&qnt, "create_Iou").contains(".amount > 0)"));
    assert!(!action_block(&qnt, "create_SloppyIou").contains(".amount > 0)"));
    // Split's two asserts become guards and both halves are created.
    let split = action_block(&qnt, "Iou_Split");
    assert!(split.contains("(a_splitAmount > 0)") && split.contains("(a_splitAmount < x"));
    assert!(split.contains("nextCid' = nextCid + 2"));
    // Duplicate is non-consuming: nothing is removed, one contract is added.
    let dup = action_block(&qnt, "SloppyIou_Duplicate");
    assert!(!dup.contains("exclude(") && dup.contains("nextCid' = nextCid + 1"));
    // Redeem's controller is the argument, so any stakeholder can name itself.
    assert!(action_block(&qnt, "SloppyIou_Redeem").contains("Set(a_actor).subseteq(Set(actor))"));
    // Merge fetches and archives `other` with the authority of this contract.
    let merge = action_block(&qnt, "SloppyIou_Merge");
    assert!(merge.contains(".keys().contains(a_other)"));
    assert!(merge.contains(".keys().exclude(Set(a_other))"));
    // The merged-in contract comes from the argument, so the submitter must
    // see it unless DISCLOSED (#13).
    assert!(merge.contains(
        "(DISCLOSED or a_other >= nextCid or Set(f24.issuer).union(Set(f24.owner)).exists(p => Set(actor).contains(p)))"
    ));
    // `other` is fetched and then archived: its visibility is guarded once.
    assert_eq!(merge.matches("(DISCLOSED or a_other >= nextCid").count(), 1);
    // Interface choices become actions of each implementing template, with
    // the controller taken from the interface instance.
    let give = action_block(&qnt, "Iou_Asset_GiveAway");
    assert!(give.contains(".owner).subseteq(Set(actor))") && give.contains("owner: a_newHolder"));
    assert!(!qnt.contains("// Not translated:"));
}

/// Runs Quint when QUINT names the command (`just test` sets it to
/// `bun --bun <path to quint>`); skipped otherwise.
#[test]
fn quint_finds_the_duplicate_mint() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let dir = root().join("samples/quint");
    let check = |inv: &str, steps: &str, samples: &str| {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args([
                "run",
                "props.qnt",
                "--main=props",
                &format!("--invariant={inv}"),
            ])
            .args([
                &format!("--max-steps={steps}"),
                &format!("--max-samples={samples}"),
            ])
            .args(["--backend=typescript", "--seed=7"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let dup = check("noMintSloppyIou", "3", "5000");
    assert!(dup.contains("❌ noMintSloppyIou"), "{dup}");
    assert!(dup.contains("lastAction: \"SloppyIou.Duplicate\""), "{dup}");
    let merge = check("noMintSloppyIouBesidesDuplicate", "3", "5000");
    assert!(merge.contains("lastAction: \"SloppyIou.Merge\""), "{merge}");
    let iou = check("safeIou", "6", "1000");
    assert!(iou.contains("[ok] No violation found"), "{iou}");
}

fn vault_dar() -> PathBuf {
    root().join("samples/vault/lfaudit-vault-1.0.0.dar")
}

#[test]
fn vault_model_is_derived_from_the_compiled_choices() {
    let (code, qnt) = run(&["quint", "--multi-party", vault_dar().to_str().unwrap()]);
    assert_eq!(code, 0);
    let saved = std::fs::read_to_string(root().join("samples/vault/vault.qnt")).unwrap();
    assert_eq!(
        qnt, saved,
        "samples/vault/vault.qnt is stale: run `just vault`"
    );
    assert!(!qnt.contains("// Not translated:"));
    // Two controllers: with --multi-party the depositor and the operator can
    // be different submitters.
    let dep = action_block(&qnt, "Vault_Vault_Deposit");
    assert!(dep.contains("nondet coActor = PARTIES.oneOf()"));
    assert!(dep.contains(".operator).subseteq(Set(actor, coActor))"));
    assert!(dep.contains("lastActors' = Set(actor, coActor)"));
    // `if shares == 0 then amount else amount * shares / deposited`: the
    // division only fails in the else branch, so its zero check is
    // conditioned on that branch and the first deposit is possible.
    assert!(dep.contains("((x11.shares == 0) or not((x11.deposited == 0)))"));
    // `amount * shares / deposited` on Decimals: fixed point, rounded half to
    // even at scale 10 like Daml (#12).
    assert!(dep.contains(
        "roundHalfEven(roundHalfEven(f12.amount * x11.shares, 10000000000) * 10000000000, x11.deposited)"
    ));
    assert!(qnt.contains("pure val SCALE: int = 10000000000"));
    // AlwaysSplit has one Withdraw path (always split), Correct has two,
    // which #46 merges into one.
    let (_, rep) = run(&[
        "quint",
        "--multi-party",
        "--report",
        vault_dar().to_str().unwrap(),
    ]);
    let rep: serde_json::Value = serde_json::from_str(&rep).unwrap();
    let paths = |a: &str| {
        rep["translated"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["action"] == a)
            .unwrap()["paths"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(paths("Vault.Vault_Withdraw"), 1);
    assert_eq!(paths("VaultAlwaysSplit.VaultAlwaysSplit_Withdraw"), 1);
}

/// The vault benchmark (#10); runs only when QUINT is set.
#[test]
fn quint_tells_the_vault_variants_apart() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let check = |variant: &str, inv: &str| {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(root().join("samples/vault"))
            .args(["run", "props.qnt", "--main=props"])
            .arg(format!("--init=init{variant}"))
            .arg(format!("--step=step{variant}"))
            .arg(format!("--invariant={inv}"))
            .args([
                "--max-steps=6",
                "--max-samples=500",
                "--backend=typescript",
                "--seed=7",
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let r = check("Correct", "neverEmptied");
    assert!(r.contains("lastAction: \"Vault.Vault_Withdraw\""), "{r}");
    let r = check("AlwaysSplit", "neverEmptied");
    assert!(r.contains("[ok] No violation found"), "{r}");
    let r = check("NoArchive", "singleVault");
    assert!(
        r.contains("lastAction: \"VaultNoArchive.VaultNoArchive_Deposit\""),
        "{r}"
    );
}

/// A model without its "Mode" paragraph, the one part of the header that
/// names the mode.
fn without_mode(qnt: &str) -> String {
    let mut out = Vec::new();
    let mut skip = false;
    for l in qnt.lines() {
        if l.starts_with("// - Mode ") {
            skip = true;
        } else if skip && !l.starts_with("//   ") {
            skip = false;
        }
        if !skip {
            out.push(l);
        }
    }
    out.join("\n")
}

#[test]
fn any_value_changes_nothing_that_is_fully_translated() {
    // The sample and the vault have nothing to approximate, so --any-value
    // must give the same models apart from the line naming the mode, and the
    // report lists no approximated action.
    for (dar, saved, flags) in [
        (sample_dar(), "samples/quint/dar_audit_sample.qnt", vec![]),
        (vault_dar(), "samples/vault/vault.qnt", vec!["--multi-party"]),
    ] {
        let dar = dar.to_str().unwrap().to_string();
        let mut args = vec!["quint", "--any-value"];
        args.extend(flags.iter().copied());
        args.push(&dar);
        let (code, qnt) = run(&args);
        assert_eq!(code, 0);
        let saved = std::fs::read_to_string(root().join(saved)).unwrap();
        assert!(qnt.contains("// - Mode --any-value:") && saved.contains("// - Mode default:"));
        assert_eq!(without_mode(&qnt), without_mode(&saved));
        args.insert(1, "--report");
        let rep = report(&args);
        assert_eq!(rep["approximated"], serde_json::json!([]));
        assert_eq!(rep["any_value"], true);
    }
}

fn approx_dar() -> PathBuf {
    root().join("samples/approx/lfaudit-approx-1.0.0.dar")
}

fn report(args: &[&str]) -> serde_json::Value {
    let (code, rep) = run(args);
    assert_eq!(code, 0);
    serde_json::from_str(&rep).unwrap()
}

#[test]
fn any_value_keeps_the_choices_the_default_drops() {
    let dar = approx_dar();
    let dar = dar.to_str().unwrap();
    let pairs = |rep: &serde_json::Value, key: &str, why: &str| -> serde_json::Value {
        rep[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| {
                let w = if d[why].is_array() { &d[why][0] } else { &d[why] };
                serde_json::json!([d["action"], w])
            })
            .collect::<Vec<_>>()
            .into()
    };
    let sorting = "sorting or deduplicating a list of unknown length";
    let unknown = serde_json::json!([
        ["create Sealed", "builtin SHA256_TEXT"],
        ["Club.Archive", sorting],
        ["Host.Archive", sorting],
        ["Locker.ArchiveAny", sorting],
        ["Locker.Prune", "recursive data type Shape"],
        ["Locker.TakeSmallest", sorting],
        ["Locker.Pack", sorting],
        ["Locker.Unlock", "builtin SHA256_TEXT"],
    ]);
    // A limit of the translation: dropped in both modes.
    let budget = serde_json::json!(["Locker.PayCountdown", "evaluation budget exhausted"]);

    // Default: each Locker choice that needs a value the evaluator cannot
    // compute is dropped, and so is the one that exhausts the budget.
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    let saved = std::fs::read_to_string(root().join("samples/approx/approx.qnt")).unwrap();
    assert_eq!(qnt, saved, "samples/approx/approx.qnt is stale");
    assert!(!qnt.contains("action Locker_Unlock"));
    let rep = report(&["quint", "--report", dar]);
    let mut want = unknown.as_array().unwrap().clone();
    want.insert(7, budget.clone());
    assert_eq!(pairs(&rep, "dropped", "reason"), serde_json::Value::from(want));
    assert_eq!(rep["approximated"], serde_json::json!([]));
    assert_eq!(rep["any_value"], false);
    assert!(qnt.contains("// - Mode default:"));

    // --any-value: the same choices are kept and listed as approximated. The
    // budget is a limit of the translation, so PayCountdown is still dropped.
    let (code, qnt) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    let saved = std::fs::read_to_string(root().join("samples/approx/approx_any.qnt")).unwrap();
    assert_eq!(qnt, saved, "samples/approx/approx_any.qnt is stale");
    assert!(qnt.contains("// Approximated (--any-value"));
    assert!(qnt.contains("// - Mode --any-value:"));
    assert!(!qnt.contains("action Locker_PayCountdown"));
    let rep = report(&["quint", "--any-value", "--report", dar]);
    assert_eq!(pairs(&rep, "dropped", "reason"), serde_json::json!([budget]));
    assert_eq!(pairs(&rep, "approximated", "why"), unknown);
    assert_eq!(rep["any_value"], true);
    // An unknown condition in `ensure` (a hash).
    let sealed = action_block(&qnt, "create_Sealed");
    let c = sealed.split("nondet ").find(|l| l.contains("= Set(true, false).oneOf()")).unwrap();
    let c = c.split(' ').next().unwrap();
    assert!(sealed.contains(&format!("        {c},")), "{sealed}");
    // Unknown parties: a whole observer list is any non-empty set of
    // parties, one observer is any party.
    let club = action_block(&qnt, "Club_Archive");
    assert!(club.contains("= PARTIES.powerset().exclude(Set(Set())).oneOf()"), "{club}");
    let host = action_block(&qnt, "Host_Archive");
    assert!(host.contains(".union(Set(any"), "{host}");
    // An unknown contract id may be one created earlier in the transaction
    // (here the Payout just created: nextCid + 0).
    let arch = action_block(&qnt, "Locker_ArchiveAny");
    assert!(arch.contains(" = 0.to(nextCid + 1).oneOf()"), "{arch}");
    // Unknown values of every shape: a list of up to 2 elements (so the
    // action is bounded), an optional, a map and a record field by field.
    let pack = action_block(&qnt, "Locker_Pack");
    assert!(pack.contains("= Set(0, 1, 2).oneOf()") && pack.contains("].slice(0, any"), "{pack}");
    assert!(pack.contains("best: (if (any") && pack.contains("Set() else Set(any"), "{pack}");
    assert!(pack.contains("index: (if (any") && pack.contains("Map() else Map(any"), "{pack}");
    assert!(pack.contains("first: { from_: any"), "{pack}");
    assert_eq!(rep["bounded"], serde_json::json!(["Locker.Pack"]));
    // The hash comparison becomes an unknown condition.
    let unlock = action_block(&qnt, "Locker_Unlock");
    let b = any_bool(unlock);
    assert!(unlock.contains(&format!("{b},")));
    // `case shape of` on a recursive value may take either alternative:
    // one creates a Payout, one does not. Merged (#46), the Payout map is
    // the one alternative's or the other's.
    let prune = action_block(&qnt, "Locker_Prune");
    let b = any_bool(prune);
    assert!(prune.contains(&format!(" = if ({b}) (Payout_acs, 0) else {{ ")), "{prune}");
    assert!(prune.contains("Payout_acs' = j"), "{prune}");
    // `case sort amounts of`: the empty-list alternative aborts, the other
    // pays out an unknown amount.
    let take = action_block(&qnt, "Locker_TakeSmallest");
    assert!(take.contains(&format!("not({}),", any_bool(take))));
    let amount = take.split("amount: ").nth(1).unwrap().split(' ').next().unwrap();
    assert!(amount.starts_with("any"), "{take}");
    assert!(take.contains(&format!("nondet {amount} = AMOUNTS.oneOf()")));
    // Sorting a list of known length runs the real sort, in both modes.
    let fixed = action_block(&qnt, "Locker_TakeSmallestFixed");
    assert!(fixed.contains("amount: 1 }") && !fixed.contains("any"));
    assert!(action_block(&saved_default(), "Locker_TakeSmallestFixed").contains("amount: 1 }"));
    // A list of records with more than 1000 possible values is built element
    // by element, and each record field by field, instead of enumerating
    // every list.
    let book = action_block(&qnt, "create_Book");
    assert!(book.contains("nondet v_entries__len = Set(0, 1, 2).oneOf()"));
    assert!(book.contains("nondet v_entries__1__price = AMOUNTS.oneOf()"));
    assert!(book.contains(
        "entries: [{ from_: v_entries__0__from, to: v_entries__0__to, qty: v_entries__0__qty, price: v_entries__0__price }, { from_: v_entries__1__from, to: v_entries__1__to, qty: v_entries__1__qty, price: v_entries__1__price }].slice(0, v_entries__len)"
    ));
    assert!(!book.contains("DOM"));
    let paths = |a: &str| {
        rep["translated"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["action"] == a)
            .unwrap()["paths"]
            .as_u64()
            .unwrap()
    };
    assert_eq!(paths("Locker.Prune"), 1);
    assert_eq!(paths("Locker.TakeSmallest"), 1);
    let unmerged = report(&["quint", "--any-value", "--report", "--no-merge", dar]);
    let prune = unmerged["translated"].as_array().unwrap().iter().find(|t| t["action"] == "Locker.Prune");
    assert_eq!(prune.unwrap()["paths"], 2);
}

/// The one nondeterministic `anyb_N` boolean an action declares.
fn any_bool(block: &str) -> &str {
    let decl: Vec<&str> = block
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nondet "))
        .filter_map(|l| l.strip_suffix(" = Set(true, false).oneOf()"))
        .filter(|n| n.starts_with("anyb_"))
        .collect();
    assert_eq!(decl.len(), 1, "{block}");
    decl[0]
}

fn saved_default() -> String {
    std::fs::read_to_string(root().join("samples/approx/approx.qnt")).unwrap()
}

/// The point of --any-value: a property that holds only because the default
/// dropped the choices that break it is violated once they are kept. Runs
/// only when QUINT is set.
#[test]
fn quint_finds_what_dropped_choices_hide() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let src = root().join("samples/approx");
    let check = |model: &str, inv: &str| {
        // props.qnt imports "./approx", so each model runs in its own copy.
        let dir = root().join("target/approx-test").join(model);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(src.join("props.qnt"), dir.join("props.qnt")).unwrap();
        std::fs::copy(src.join(model), dir.join("approx.qnt")).unwrap();
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "props.qnt", "--main=props"])
            .arg(format!("--invariant={inv}"))
            .args([
                "--max-steps=4",
                "--max-samples=2000",
                "--backend=typescript",
                "--seed=7",
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    for inv in ["onlyGuardianRemovesLocker", "payoutsAreSelfIssued"] {
        let r = check("approx.qnt", inv);
        assert!(r.contains("[ok] No violation found"), "{r}");
    }
    // The violating step is one of the choices only --any-value keeps.
    let culprit = |r: &str| {
        r.lines()
            .filter_map(|l| l.trim().strip_prefix("lastAction: "))
            .last()
            .map(|a| a.trim_end_matches(',').trim_matches('"').to_string())
            .unwrap_or_default()
    };
    let r = check("approx_any.qnt", "onlyGuardianRemovesLocker");
    assert!(r.contains("❌ onlyGuardianRemovesLocker"), "{r}");
    let c = culprit(&r);
    assert!(["Locker.Unlock", "Locker.TakeSmallest", "Locker.Prune"].contains(&c.as_str()), "{c}: {r}");
    let r = check("approx_any.qnt", "payoutsAreSelfIssued");
    assert!(r.contains("❌ payoutsAreSelfIssued"), "{r}");
    let c = culprit(&r);
    assert!(["Locker.TakeSmallest", "Locker.Prune"].contains(&c.as_str()), "{c}: {r}");
}

fn iface_dar() -> PathBuf {
    root().join("samples/iface/lfaudit-iface-1.0.0.dar")
}
fn impl_dar() -> PathBuf {
    root().join("samples/iface/lfaudit-impl-1.0.0.dar")
}
fn actions(rep: &serde_json::Value, key: &str) -> Vec<String> {
    rep[key]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap().to_string())
        .collect()
}

/// Issue #26: an interface's implementer lives in a package that depends on
/// the interface's package, so the interface's own DAR never contains it.
/// `--with` brings it in.
#[test]
fn with_takes_implementers_from_another_dar() {
    let (iface, imp) = (iface_dar(), impl_dar());
    let (iface, imp) = (iface.to_str().unwrap(), imp.to_str().unwrap());

    let alone = report(&["quint", iface, "--report"]);
    assert_eq!(actions(&alone, "translated"), ["create Wallet", "Wallet.Archive"]);
    let dropped: Vec<(String, String)> = alone["dropped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["action"].as_str().unwrap().into(), a["reason"].as_str().unwrap().into()))
        .collect();
    assert_eq!(
        dropped,
        [
            ("Wallet.Send".into(), "no modelled template implements Token".into()),
            ("Badge.ShowHolder".into(), "no template in the model implements this interface".into()),
            ("Badge.Archive".into(), "no template in the model implements this interface".into()),
            ("Token.Archive".into(), "no template in the model implements this interface".into()),
            ("Token.Transfer".into(), "no template in the model implements this interface".into()),
        ]
    );
    assert_eq!(alone["with"], serde_json::json!([]));

    let with = report(&["quint", iface, "--with", imp, "--report"]);
    assert_eq!(
        actions(&with, "translated"),
        [
            "create Wallet",
            "create Coin",
            "create Pass",
            "Wallet.Archive",
            "Wallet.Send",
            "Coin.Archive",
            "Pass.Archive",
            "Coin.Token.Archive",
            "Coin.Token.Transfer",
            "Pass.Badge.ShowHolder",
            "Pass.Badge.Archive",
        ]
    );
    assert!(actions(&with, "dropped").is_empty());
    // Pass implements only Badge, which nothing uses: only the search for
    // implementers of the main package's own interfaces brings it in.
    assert_eq!(with["imported_templates"], serde_json::json!(["Coin", "Pass"]));
    assert_eq!(with["with"], serde_json::json!(["lfaudit-impl-1.0.0.dar"]));

    // The committed model is what the generator writes, header line included.
    let (code, qnt) = run(&["quint", iface, "--with", imp]);
    assert_eq!(code, 0);
    assert!(qnt.contains("// - Templates from lfaudit-impl-1.0.0.dar take part only as implementers"));
    let saved = std::fs::read_to_string(root().join("samples/iface/iface.qnt")).unwrap();
    assert_eq!(qnt, saved, "samples/iface/iface.qnt is stale");
    // Send fetches and exercises the coin through the interface: one path,
    // guarded by Coin's map, with Coin's Transfer inlined.
    let send = action_block(&qnt, "Wallet_Send");
    assert!(send.contains("Coin_acs"), "{send}");
}



/// Two versions of the implementer's package (lfaudit-impl 1.0.0 and 1.1.0)
/// give one Coin, from the higher version, whatever the order on the command
/// line: with smart contract upgrades they are one template.
#[test]
fn with_keeps_one_version_of_an_implementer() {
    let iface = iface_dar();
    let old = impl_dar();
    let new = root().join("samples/iface/lfaudit-impl-1.1.0.dar");
    let (iface, old, new) = (iface.to_str().unwrap(), old.to_str().unwrap(), new.to_str().unwrap());
    for pair in [format!("{old},{new}"), format!("{new},{old}")] {
        let rep = report(&["quint", iface, "--with", &pair, "--report"]);
        assert_eq!(rep["imported_templates"], serde_json::json!(["Coin", "Pass"]), "{pair}");
        let (code, qnt) = run(&["quint", iface, "--with", &pair]);
        assert_eq!(code, 0);
        // 1.1.0's Coin needs an amount of at least 1.0 (SCALE = 10^10).
        let create = action_block(&qnt, "create_Coin");
        assert!(create.contains(">= 10000000000"), "{pair}: {create}");
    }
}

/// A package that is already loaded is not loaded twice, and a DAR that adds
/// nothing changes no action.
#[test]
fn with_the_same_dar_changes_no_action() {
    let iface = iface_dar();
    let iface = iface.to_str().unwrap();
    let alone = report(&["quint", iface, "--report"]);
    let twice = report(&["quint", iface, "--with", iface, "--report"]);
    for k in ["translated", "dropped", "imported_templates"] {
        assert_eq!(alone[k], twice[k], "{k}");
    }
}

#[test]
fn with_a_missing_dar_is_an_error() {
    let iface = iface_dar();
    let (code, out) = run(&["quint", iface.to_str().unwrap(), "--with", "no/such.dar"]);
    assert_ne!(code, 0);
    assert!(out.is_empty());
}

/// The point of --with: Quint sees the moves that go through the interface.
/// Runs only when QUINT is set.
#[test]
fn quint_follows_choices_through_an_implementer_from_another_dar() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let run_inv = |inv: &str| {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(root().join("samples/iface"))
            .args(["run", "props.qnt", "--main=props"])
            .arg(format!("--invariant={inv}"))
            .args([
                "--max-steps=4",
                "--max-samples=4000",
                "--backend=typescript",
                "--seed=7",
            ])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let last = |r: &str| {
        r.lines()
            .filter_map(|l| l.trim().strip_prefix("lastAction: "))
            .last()
            .map(|a| a.trim_end_matches(',').trim_matches('"').to_string())
            .unwrap_or_default()
    };
    let r = run_inv("onlyIssuerRemovesCoin");
    assert!(r.contains("❌ onlyIssuerRemovesCoin"), "{r}");
    let c = last(&r);
    assert!(["Coin.Token.Transfer", "Wallet.Send"].contains(&c.as_str()), "{c}: {r}");
    let r = run_inv("sendNeverFires");
    assert!(r.contains("❌ sendNeverFires"), "{r}");
    assert_eq!(last(&r), "Wallet.Send", "{r}");
}

fn meta_dar() -> PathBuf {
    root().join("samples/meta/lfaudit-meta-1.0.0.dar")
}

/// Issue #28: `DA.Text.splitOn` on an unknown text recurses over the
/// characters of the text. With --any-value a `case` on an unknown list takes
/// both alternatives, so the recursion never ends on its own: it used to run
/// until the evaluation budget dropped the choice.
#[test]
fn any_value_stops_recursion_over_an_unknown_text() {
    let dar = meta_dar();
    let dar = dar.to_str().unwrap();
    let dropped = |rep: &serde_json::Value| -> Vec<(String, String)> {
        rep["dropped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["action"].as_str().unwrap().into(), d["reason"].as_str().unwrap().into()))
            .collect()
    };
    let pair = |a: &str, r: &str| (a.to_string(), r.to_string());
    // Default: the unknown text drops both choices, as before.
    let rep = report(&["quint", "--report", dar]);
    assert_eq!(
        dropped(&rep),
        vec![
            pair("Listing.Claim", "builtin EXPLODE_TEXT"),
            pair("Listing.Tag", "builtin EXPLODE_TEXT"),
            pair("Listing.Pick", "builtin EXPLODE_TEXT"),
            pair("Shared.Archive", "builtin EXPLODE_TEXT")
        ]
    );
    // --any-value: the number of tags is any amount, so Tag is kept and
    // listed as approximated.
    let rep = report(&["quint", "--any-value", "--report", dar]);
    assert_eq!(
        rep["approximated"],
        serde_json::json!([
            {"action": "Listing.Tag", "why": ["builtin EXPLODE_TEXT"]},
            {"action": "Listing.Pick", "why": ["builtin EXPLODE_TEXT"]},
            {"action": "Shared.Archive", "why": ["builtin EXPLODE_TEXT"]}
        ])
    );
    let (code, qnt) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    let tag = action_block(&qnt, "Listing_Tag");
    let count = tag.split("count: ").nth(1).unwrap().split(' ').next().unwrap();
    assert!(count.starts_with("any"), "{tag}");
    assert!(tag.contains(&format!("nondet {count} = AMOUNTS.oneOf()")), "{tag}");
    // Claim's update is decided by a search through the unknown list, as
    // deep as the list is long: no bound covers it, so the choice is dropped
    // and says why, instead of being kept without the updates past the cut.
    assert_eq!(
        dropped(&rep),
        vec![pair("Listing.Claim", "case on an unknown value nested more than 32 deep")]
    );
    assert!(!qnt.contains("action Listing_Claim"));
    // Pick's update is decided by five nested cases on the unknown list: a
    // finite nesting stays below the cut, so both updates are kept, on six
    // paths unmerged (the list ends after 0 to 4 elements, or has 5 or more)
    // and on one merged (#46).
    let paths = rep["translated"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["action"] == "Listing.Pick")
        .unwrap()["paths"]
        .as_u64()
        .unwrap();
    assert_eq!(paths, 1);
    let unmerged = report(&["quint", "--any-value", "--report", "--no-merge", dar]);
    let paths = unmerged["translated"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["action"] == "Listing.Pick")
        .unwrap()["paths"]
        .as_u64()
        .unwrap();
    assert_eq!(paths, 6);
    let pick = action_block(&qnt, "Listing_Pick");
    assert!(pick.contains("count: 5 }") && pick.contains("count: 0 }"), "{pick}");
    // The five merges nest, and each `ok` is written once: a fork's tuple
    // `j` leaves out the `ok`s of the forks inside its branches, so the
    // text does not double with each level.
    let oks: Vec<&str> = pick.split("val ok").skip(1).map(|r| r.split(' ').next().unwrap()).collect();
    let mut once = oks.clone();
    once.dedup();
    assert_eq!((oks.len(), once.len()), (5, 5), "{pick}");
}

/// Issue #33: a party list with an unknown branch, `if c then [] else
/// <unknown>`, as Splice builds extra executors from metadata. With
/// --any-value the unknown rest becomes any non-empty set of parties beside
/// the known ones, instead of dropping every action that needs the
/// stakeholders.
#[test]
fn any_value_approximates_a_party_list_with_an_unknown_branch() {
    let dar = meta_dar();
    let dar = dar.to_str().unwrap();
    // Default: Shared.Archive needs the stakeholders, so it is dropped.
    let rep = report(&["quint", "--report", dar]);
    let dropped: Vec<&str> =
        rep["dropped"].as_array().unwrap().iter().map(|d| d["action"].as_str().unwrap()).collect();
    assert!(dropped.contains(&"Shared.Archive"), "{rep}");
    // --any-value: kept, with the stakeholders as the signatory united with
    // any non-empty set of parties.
    let (code, qnt) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    let arch = action_block(&qnt, "Shared_Archive");
    let decl = arch
        .lines()
        .filter_map(|l| l.trim().strip_prefix("nondet "))
        .find(|l| l.ends_with(" = PARTIES.powerset().exclude(Set(Set())).oneOf()"))
        .unwrap_or_else(|| panic!("{arch}"));
    let any = decl.split(' ').next().unwrap();
    assert!(
        arch.contains(&format!("Set(Shared_acs.get(self).operator).union({any}).contains(actor)")),
        "{arch}"
    );
}

// ---- Mermaid diagrams (issue #41) ----

/// `lfaudit` with these arguments must print exactly the checked-in file.
fn assert_diagram(args: &[&str], file: &str) {
    let (code, out) = run(args);
    assert_eq!(code, 0, "lfaudit {args:?} failed");
    let path = root().join(file);
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(!out.is_empty(), "lfaudit {args:?} printed nothing");
    assert_eq!(out, saved, "{file} differs from the generator's output: run `just diagrams`");
}

#[test]
fn checked_in_diagrams_match_the_generator() {
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let (sample, vault, approx) = (s(sample_dar()), s(vault_dar()), s(approx_dar()));
    let (iface, imp) = (s(iface_dar()), s(impl_dar()));
    assert_diagram(&["diagram", &sample], "samples/diagrams/sample.md");
    assert_diagram(&["diagram", &vault, "--multi-party"], "samples/diagrams/vault.md");
    assert_diagram(&["diagram", &approx], "samples/diagrams/approx.md");
    assert_diagram(&["diagram", &approx, "--any-value"], "samples/diagrams/approx-any-value.md");
    assert_diagram(&["diagram", &iface, "--with", &imp], "samples/diagrams/iface.md");
    let traces = [
        ("samples/quint/out", "noMintSloppyIou", "noMintSloppyIou", "sample", &sample),
        ("samples/quint/out", "noMintSloppyIouBesidesDuplicate", "noMintSloppyIouBesidesDuplicate", "sample", &sample),
        ("samples/quint/out", "noTheftSloppyIou-disclosed", "noTheftSloppyIou", "sample", &sample),
        ("samples/vault/out", "Correct-neverEmptied", "neverEmptied", "vault", &vault),
        ("samples/vault/out", "NoArchive-singleVault", "singleVault", "vault", &vault),
    ];
    for (dir, name, prop, model, dar) in traces {
        let itf = s(root().join(format!("{dir}/{name}.itf.json")));
        let title = format!("{model}: {name}");
        assert_diagram(
            &["trace", &itf, "--dar", dar, "--violation", prop, "--title", &title],
            &format!("samples/diagrams/traces/{name}.md"),
        );
    }
}

/// The Mermaid class of each choice node: choice name -> class.
fn choice_classes(md: &str) -> std::collections::BTreeMap<String, String> {
    md.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.split_once("([\"")?.1;
            let name = rest.split("<br/>").next()?.to_string();
            let class = l.rsplit_once(":::")?.1.to_string();
            Some((name, class))
        })
        .collect()
}

#[test]
fn diagram_colours_each_choice_as_the_quint_report_does() {
    let approx = approx_dar();
    let approx = approx.to_str().unwrap();
    let sample = sample_dar();
    let sample = sample.to_str().unwrap();
    for args in [vec![sample], vec![approx], vec![approx, "--any-value"], vec![approx, "--no-merge"]] {
        let mut d = vec!["diagram"];
        d.extend(&args);
        let (_, md) = run(&d);
        let classes = choice_classes(&md);
        let mut q = vec!["quint", "--report"];
        q.extend(&args);
        let rep = report(&q);
        let approximated = actions(&rep, "approximated");
        let mut checked = 0;
        for (key, class) in [("translated", "modelled"), ("dropped", "dropped")] {
            for a in actions(&rep, key) {
                let want = if approximated.contains(&a) { "approx" } else { class };
                // A create colours its template's box.
                if let Some(t) = a.strip_prefix("create ") {
                    let line = md
                        .lines()
                        .find(|l| l.contains(&format!("[\"<b>{t}</b>")))
                        .unwrap_or_else(|| panic!("no box for {t}:\n{md}"));
                    assert!(line.ends_with(&format!(":::{want}")), "{a}: {line}");
                    checked += 1;
                    continue;
                }
                // Template choices (`T.C`); interface choices (`T.I.C`) are
                // checked in `interface_choices_take_their_colour_from_the_quint_report`.
                let parts: Vec<&str> = a.split('.').collect();
                if parts.len() != 2 || parts[1] == "Archive" {
                    continue;
                }
                assert_eq!(
                    classes.get(parts[1]).map(String::as_str),
                    Some(want),
                    "{a} in {args:?}:\n{md}"
                );
                checked += 1;
            }
        }
        assert!(checked >= 3, "too few choices checked for {args:?}");
    }
}

#[test]
fn diagram_shows_why_a_choice_is_left_out() {
    let approx = approx_dar();
    let approx = approx.to_str().unwrap();
    let (_, md) = run(&["diagram", approx]);
    // `ArchiveAny` sorts a list of unknown length, so the default mode drops it.
    assert!(md.contains("C6([\"ArchiveAny<br/>controller: guardian\"]):::dropped"), "{md}");
    assert!(
        md.contains("| **left out**: sorting or deduplicating a list of unknown length |"),
        "{md}"
    );
    // `Many` has more than 64 paths unless forks are merged: `--no-merge`
    // reaches the generator, and the reason shows.
    assert!(md.contains("C8([\"Many<br/>controller: guardian\"]):::modelled"), "{md}");
    let (_, md) = run(&["diagram", approx, "--no-merge"]);
    assert!(md.contains("C8([\"Many<br/>controller: guardian\"]):::dropped"), "{md}");
    assert!(
        md.contains("| `Locker` | `Many` (consuming) | controller: guardian | create Approx:Payout | **left out**: more than 64 paths |"),
        "{md}"
    );
    // With --any-value the same choices are kept, with unknown values.
    let (_, md) = run(&["diagram", approx, "--any-value"]);
    assert!(md.contains("C6([\"ArchiveAny<br/>controller: guardian\"]):::approx"), "{md}");
    assert!(md.contains("Prune<br/>controller: owner\"]):::approx"), "{md}");
    assert!(md.contains("in the model with unknown values"), "{md}");
}

#[test]
fn diagram_draws_what_each_choice_does() {
    let (_, md) = run(&["diagram", sample_dar().to_str().unwrap()]);
    for needle in [
        // Duplicate leaves its contract active and creates another: the planted mint.
        "C5 -.->|non-consuming| T4",
        "C5 -->|creates| T4",
        "C5([\"Duplicate<br/>controller: owner\"])",
        // Merge fetches and archives a second SloppyIou.
        "C7 -->|archives| T4",
        "C7 -.->|fetches| T4",
        "T1 -. implements .-> I9",
        "Redeem<br/>controller: arg.actor",
        "<b>Iou</b><br/>signatory: issuer<br/>observer: owner",
    ] {
        assert!(md.contains(needle), "missing {needle}:\n{md}");
    }
    assert!(!md.contains("([\"Archive<br/>"), "Archive choices are drawn:\n{md}");
}

#[test]
fn trace_shows_submitters_actions_and_contracts() {
    let itf = root().join("samples/quint/out/noMintSloppyIou.itf.json");
    let (code, md) = run(&["trace", itf.to_str().unwrap()]);
    assert_eq!(code, 0);
    // Without the DAR, Numeric amounts stay fixed-point ints of the model.
    assert!(md.contains("P2->>L: 2. SloppyIou.Duplicate"), "{md}");
    assert!(md.contains("amount: 100000000000"), "{md}");
    assert!(!md.contains("violated"), "{md}");
    let (_, md) = run(&[
        "trace",
        itf.to_str().unwrap(),
        "--dar",
        sample_dar().to_str().unwrap(),
        "--violation",
        "noMintSloppyIou",
    ]);
    assert!(md.contains("+ SloppyIou #35;1 {issuer: bob, owner: bank, amount: 10}"), "{md}");
    assert!(md.contains("❌ noMintSloppyIou is violated in this state"), "{md}");
    // Multi-party: both submitters of the vault deposit.
    let itf = root().join("samples/vault/out/Correct-neverEmptied.itf.json");
    let (_, md) = run(&["trace", itf.to_str().unwrap()]);
    assert!(md.contains("P1->>L: 1. Vault.Vault_Deposit (with bank)"), "{md}");
    assert!(md.contains("from its submitter (the first in alphabetical order"), "{md}");
}

#[test]
fn trace_of_something_else_is_an_error() {
    let (code, _) = run(&["trace", root().join("Cargo.toml").to_str().unwrap()]);
    assert_ne!(code, 0);
    // JSON, but not a trace.
    let json = std::env::temp_dir().join(format!("lfaudit-not-a-trace-{}.json", std::process::id()));
    std::fs::write(&json, r#"{"vars": []}"#).unwrap();
    let (code, out) = run(&["trace", json.to_str().unwrap()]);
    std::fs::remove_file(&json).unwrap();
    assert_ne!(code, 0, "{out}");
}

#[test]
fn interface_choices_take_their_colour_from_the_quint_report() {
    let iface = iface_dar();
    let imp = impl_dar();
    // Without implementers the generator drops `I.C`, and the diagram says why.
    let (_, md) = run(&["diagram", iface.to_str().unwrap()]);
    let rep = report(&["quint", "--report", iface.to_str().unwrap()]);
    assert!(actions(&rep, "dropped").contains(&"Token.Transfer".to_string()));
    assert!(md.contains("Transfer<br/>controller: getOwner(this)\"]):::dropped"), "{md}");
    assert!(
        md.contains("**left out**: no template in the model implements this interface |"),
        "{md}"
    );
    // With them (`--with`), one action per implementer, `T.I.C`.
    let (_, md) = run(&["diagram", iface.to_str().unwrap(), "--with", imp.to_str().unwrap()]);
    let rep = report(&["quint", "--report", iface.to_str().unwrap(), "--with", imp.to_str().unwrap()]);
    let translated = actions(&rep, "translated");
    for (t, i, c) in [("Coin", "Token", "Transfer"), ("Pass", "Badge", "ShowHolder")] {
        assert!(translated.contains(&format!("{t}.{i}.{c}")), "{translated:?}");
        assert!(md.contains(&format!("{c}<br/>controller:")), "{md}");
        assert!(md.contains(&format!("`{c}` (")), "{md}");
        assert!(md.contains(&format!("{t}: in the model (1 path)")), "{md}");
    }
    // The implementers are drawn, so the reader sees where the colour comes from.
    assert!(md.contains("X7 -. implements .-> I5"), "{md}");
}

/// Issue #37: observers may be an empty list, so a symbolic observer list
/// must not make the action require a non-empty set. Signatories and
/// controllers may not be empty, so symbolic signatory and controller lists
/// keep that guard. Checked as model text, in both modes.
#[test]
fn an_empty_observer_list_does_not_disable_the_action() {
    let dar = meta_dar();
    for mode in [None, Some("--any-value")] {
        let mut args = vec!["quint"];
        args.extend(mode);
        args.push(dar.to_str().unwrap());
        let (code, qnt) = run(&args);
        assert_eq!(code, 0);
        let members = "Board_acs.get(self).members.foldl(Set(), (ps_";
        let arch = action_block(&qnt, "Board_Archive");
        assert!(arch.contains(members), "{arch}");
        assert!(!arch.contains("!= Set())"), "{arch}");
        let guarded = |name: &str| {
            let block = action_block(&qnt, name);
            let guard =
                block.lines().find(|l| l.contains("!= Set())")).unwrap_or_else(|| panic!("{block}"));
            assert!(guard.contains(".members.foldl(Set(), "), "{block}");
        };
        // Controllers (Board.Clear) and signatories (create Crew).
        guarded("Board_Clear");
        guarded("create_Crew");
    }
}

fn paths_dar() -> PathBuf {
    root().join("samples/paths/lfaudit-paths-1.0.0.dar")
}

fn paths_of(rep: &serde_json::Value, action: &str) -> Option<u64> {
    rep["translated"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["action"] == action)
        .map(|a| a["paths"].as_u64().unwrap())
}

/// Issue #27: Desk.Settle has seven forks whose branches only check and pick
/// a value, 128 paths unmerged, so `--no-merge` drops it. Merged, it is one
/// path. Desk.Stamp creates in one branch only: two paths before #46, one
/// since.
#[test]
fn guard_only_forks_merge_into_one_path() {
    let dar = paths_dar();
    let dar = dar.to_str().unwrap();
    for mode in [None, Some("--any-value")] {
        let with = |extra: Option<&str>| {
            let mut args = vec!["quint", "--report"];
            args.extend(mode);
            args.extend(extra);
            args.push(dar);
            report(&args)
        };
        let merged = with(None);
        assert_eq!(paths_of(&merged, "Desk.Settle"), Some(1), "{merged}");
        assert_eq!(paths_of(&merged, "Desk.SettleSmall"), Some(1), "{merged}");
        assert_eq!(paths_of(&merged, "Desk.Stamp"), Some(1), "{merged}");
        assert_eq!(merged["merge_paths"], true);
        let unmerged = with(Some("--no-merge"));
        assert_eq!(paths_of(&unmerged, "Desk.Settle"), None, "{unmerged}");
        let dropped = &unmerged["dropped"][0];
        assert_eq!(dropped["action"], "Desk.Settle");
        assert_eq!(dropped["reason"], "more than 64 paths");
        assert_eq!(paths_of(&unmerged, "Desk.SettleSmall"), Some(8), "{unmerged}");
        assert_eq!(paths_of(&unmerged, "Desk.Stamp"), Some(2), "{unmerged}");
        assert_eq!(unmerged["merge_paths"], false);
    }
    // The merged guards, as model text.
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    let small = action_block(&qnt, "Desk_SettleSmall");
    assert!(!small.contains("any {"), "{small}");
    for guard in [
        "(if ((a_feeOverride.size() == 0)) and { (a_amount <= 10) } else and { (a_feeOverride.getOnlyElement() <= 10) }),",
        "(if (a_express) and { (a_amount > 0) } else and { (a_amount < 100) }),",
        "(if (a_a) and { not((a_amount == 10)) } else true),",
    ] {
        assert!(small.lines().any(|l| l.trim() == guard), "{guard}\n{small}");
    }
}

/// Merging changes no other fixture's choices, only how many paths some
/// have: every action keeps its status (translated, dropped and why), except
/// those named here, which merging lets through the path limit, and a
/// merged action never has more paths than unmerged.
#[test]
fn merging_changes_only_path_counts_in_other_fixtures() {
    let summary = |rep: &serde_json::Value| -> Vec<(String, String, u64)> {
        let mut v: Vec<(String, String, u64)> = rep["translated"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| (a["action"].as_str().unwrap().into(), String::new(), a["paths"].as_u64().unwrap()))
            .chain(rep["dropped"].as_array().unwrap().iter().map(|a| {
                (a["action"].as_str().unwrap().into(), a["reason"].to_string(), 0)
            }))
            .collect();
        v.sort();
        v
    };
    let mut fewer = Vec::new();
    for (dar, through) in [
        ("samples/approx/lfaudit-approx-1.0.0.dar", &["Locker.Many"][..]),
        ("samples/iface/lfaudit-iface-1.0.0.dar", &[]),
        ("samples/meta/lfaudit-meta-1.0.0.dar", &[]),
        ("samples/sdk-3.7.1/dar-audit-sample-1.0.0.dar", &[]),
        ("samples/vault/lfaudit-vault-1.0.0.dar", &[]),
    ] {
        let dar = root().join(dar);
        let dar = dar.to_str().unwrap();
        for mode in [None, Some("--any-value")] {
            let rep = |extra: Option<&str>| {
                let mut args = vec!["quint", "--report"];
                args.extend(mode);
                args.extend(extra);
                args.push(dar);
                summary(&report(&args))
            };
            let (m, u) = (rep(None), rep(Some("--no-merge")));
            for name in through {
                let u_row = u.iter().find(|r| r.0 == *name).unwrap();
                assert_eq!(u_row.1, "\"more than 64 paths\"", "{name}");
                let m_row = m.iter().find(|r| r.0 == *name).unwrap();
                assert_eq!((m_row.1.as_str(), m_row.2), ("", 1), "{name}");
            }
            let keep = |v: &[(String, String, u64)]| -> Vec<(String, String)> {
                v.iter()
                    .filter(|r| !through.contains(&r.0.as_str()))
                    .map(|r| (r.0.clone(), r.1.clone()))
                    .collect()
            };
            assert_eq!(keep(&m), keep(&u), "{dar} {mode:?}");
            for (a, b) in m.iter().zip(u.iter()).filter(|(a, _)| !through.contains(&a.0.as_str())) {
                assert!(a.2 <= b.2, "{dar} {mode:?} {a:?} {b:?}");
                if a.2 < b.2 {
                    fewer.push(format!("{} {}", a.0, mode.unwrap_or("default")));
                }
            }
        }
    }
    // The forks #46 merges in these fixtures; each had two or more paths.
    fewer.sort();
    assert_eq!(
        fewer,
        [
            "Listing.Pick --any-value",
            "Locker.Prune --any-value",
            "Vault.Vault_Withdraw --any-value",
            "Vault.Vault_Withdraw default",
            "VaultNoArchive.VaultNoArchive_Withdraw --any-value",
            "VaultNoArchive.VaultNoArchive_Withdraw default",
        ]
    );
}

/// Runs `samples/paths/props.qnt` on the paths model, merged or not, and
/// returns whether each invariant held. Only when QUINT is set. Each caller
/// passes its own `tag`, so tests running in parallel use their own files.
fn paths_verdicts(quint: &[&str], tag: &str, no_merge: bool, invs: &[&str]) -> Vec<bool> {
    let dir = root().join("target/paths-test").join(tag);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/paths/props.qnt"), dir.join("props.qnt")).unwrap();
    let (dar, out) = (paths_dar(), dir.join("paths.qnt"));
    let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
    if no_merge {
        args.push("--no-merge");
    }
    assert_eq!(run(&args).0, 0);
    invs.iter()
        .map(|inv| {
            let out = Command::new(quint[0])
                .args(&quint[1..])
                .current_dir(&dir)
                .args(["run", "props.qnt", "--main=props"])
                .arg(format!("--invariant={inv}"))
                .args([
                    "--max-steps=3",
                    "--max-samples=2000",
                    "--backend=typescript",
                    "--seed=7",
                ])
                .output()
                .unwrap();
            let r = String::from_utf8_lossy(&out.stdout).into_owned();
            let held = r.contains("[ok] No violation found");
            assert!(held || r.contains(&format!("❌ {inv}")), "{inv}: {r}");
            held
        })
        .collect()
}

/// Issue #27: the merged Settle keeps every check of its seven forks and
/// picks the right value on each side (settleChecked restates the Daml over
/// the inputs the receipt records, and holds), and every branch is reachable
/// (each no* witness is violated).
#[test]
fn merged_paths_keep_every_check_and_every_branch() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = [
        "settleChecked",
        "noDefaultFee",
        "noOverrideFee",
        "noExpress",
        "noStandard",
        "noFlag",
    ];
    let v = paths_verdicts(&quint, "witness", false, &invs);
    assert_eq!(v, [true, false, false, false, false, false], "{invs:?}");
}

/// Issue #27: merging must not change what Quint finds. SettleSmall
/// translates with and without merging; every property about it gets the
/// same verdict on both models.
#[test]
fn merging_does_not_change_quint_verdicts() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = [
        "smallChecked",
        "smallNoDefaultFee",
        "smallNoOverrideFee",
        "smallNoExpress",
        "smallNoStandard",
        "smallNoFlag",
    ];
    // The unmerged model really is the old translation.
    let dar = paths_dar();
    let rep = report(&["quint", "--report", "--no-merge", dar.to_str().unwrap()]);
    assert_eq!(paths_of(&rep, "Desk.SettleSmall"), Some(8), "{rep}");
    let merged = paths_verdicts(&quint, "diff-merged", false, &invs);
    let unmerged = paths_verdicts(&quint, "diff-unmerged", true, &invs);
    assert_eq!(merged, unmerged, "{invs:?}");
    assert_eq!(merged, [true, false, false, false, false, false], "{invs:?}");
}

/// The diagrams chapter of the book shows two diagrams inline; they must be
/// the checked-in ones, so `just diagrams` keeps the book current too.
#[test]
fn book_shows_the_checked_in_diagrams() {
    let chapter = std::fs::read_to_string(root().join("docs/book/src/quint/diagrams.md")).unwrap();
    for file in ["samples/diagrams/sample.md", "samples/diagrams/traces/noTheftSloppyIou-disclosed.md"] {
        let md = std::fs::read_to_string(root().join(file)).unwrap();
        let start = md.find("```mermaid").unwrap();
        let end = start + md[start..].find("\n```\n").unwrap() + 4;
        assert!(chapter.contains(&md[start..end]), "the book's copy of {file} is stale");
    }
}

fn effects_dar() -> PathBuf {
    root().join("samples/effects/lfaudit-effects-1.0.0.dar")
}

/// Issue #46: forks whose branches create, fetch or archive merge too.
/// Hub.Spread has seven forks that each create on one side, 128 paths
/// unmerged, so `--no-merge` drops it; Hub.Route (three forks that fetch,
/// archive and create, 8 paths) and Hub.Follow (2 paths) translate both ways.
/// Merged, each is one path.
#[test]
fn effect_forks_merge_into_one_path() {
    let dar = effects_dar();
    let dar = dar.to_str().unwrap();
    for mode in [None, Some("--any-value")] {
        let with = |extra: Option<&str>| {
            let mut args = vec!["quint", "--report"];
            args.extend(mode);
            args.extend(extra);
            args.push(dar);
            report(&args)
        };
        let merged = with(None);
        for a in ["Hub.Spread", "Hub.Route", "Hub.Follow"] {
            assert_eq!(paths_of(&merged, a), Some(1), "{a} {merged}");
        }
        assert_eq!(merged["dropped"], serde_json::json!([]));
        let unmerged = with(Some("--no-merge"));
        assert_eq!(paths_of(&unmerged, "Hub.Spread"), None, "{unmerged}");
        assert_eq!(
            unmerged["dropped"],
            serde_json::json!([{"action": "Hub.Spread", "reason": "more than 64 paths"}])
        );
        assert_eq!(paths_of(&unmerged, "Hub.Route"), Some(8), "{unmerged}");
        assert_eq!(paths_of(&unmerged, "Hub.Follow"), Some(2), "{unmerged}");
    }
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    // Seven notes at most and the log: ids nextCid + 0 to + 7. The branch
    // that creates no note skips the id the other one uses.
    let spread = action_block(&qnt, "Hub_Spread");
    assert!(spread.contains("nextCid' = nextCid + 8,"), "{spread}");
    assert!(spread.contains("SpreadLog_acs.put((nextCid + 7), "), "{spread}");
    // Route: only the branch with `a` fetches (and so sees) `src`, so after
    // the first fork `src` counts as unseen, and the archive in the second
    // fork checks again that the submitter may see it: two visibility
    // guards on `src`, one per branch that uses it.
    let route = action_block(&qnt, "Hub_Route");
    assert_eq!(route.matches("(DISCLOSED or a_src >= nextCid or ").count(), 2, "{route}");
    // Follow: the guard `ok` (the fetch's guards, in the branch that
    // fetches) comes before the tuple `j` that reads the note, so `j` is
    // never built for a missing note.
    let follow = action_block(&qnt, "Hub_Follow");
    let ok = follow.find("val ok").expect(follow);
    let j = follow.find("val j").expect(follow);
    let gate = follow[ok..j].lines().map(str::trim).find(|l| l.starts_with("ok")).unwrap();
    assert!(ok < j && gate.ends_with(','), "{follow}");
    let tuple = follow[j..].lines().next().unwrap();
    assert!(tuple.contains(" else (0, 0)"), "{tuple}");
}

/// Runs `samples/effects/props.qnt` on the effects model, merged or not, and
/// returns whether each invariant held. Only when QUINT is set.
fn effects_verdicts(quint: &[&str], tag: &str, no_merge: bool, invs: &[&str]) -> Vec<bool> {
    let dir = root().join("target/effects-test").join(tag);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/effects/props.qnt"), dir.join("props.qnt")).unwrap();
    let (dar, out) = (effects_dar(), dir.join("effects.qnt"));
    let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
    if no_merge {
        args.push("--no-merge");
    }
    assert_eq!(run(&args).0, 0);
    invs.iter()
        .map(|inv| {
            let out = Command::new(quint[0])
                .args(&quint[1..])
                .current_dir(&dir)
                .args(["run", "props.qnt", "--main=props"])
                .arg(format!("--invariant={inv}"))
                .args([
                    "--max-steps=6",
                    "--max-samples=20000",
                    "--backend=typescript",
                    "--seed=7",
                ])
                .output()
                .unwrap();
            let r = String::from_utf8_lossy(&out.stdout).into_owned();
            let held = r.contains("[ok] No violation found");
            assert!(held || r.contains(&format!("❌ {inv}")), "{inv}: {r}");
            held
        })
        .collect()
}

/// Issue #46: the merged choices keep every effect of the branch taken and
/// none of the other (spreadOk, routeOk and followOk restate the Daml over
/// the inputs the logs record, and hold), and every branch is reachable
/// (each no* witness is violated), including a Follow whose link names an
/// archived note and a Route on a note tagged 3, which only the fetching
/// branch refuses.
#[test]
fn merged_effects_keep_every_effect_and_every_branch() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = [
        "spreadOk",
        "routeOk",
        "followOk",
        "noSpreadA",
        "noSpreadNotA",
        "noRouteTag3",
        "noFollowStale",
    ];
    let v = effects_verdicts(&quint, "witness", false, &invs);
    assert_eq!(v, [true, true, true, false, false, false, false], "{invs:?}");
}

/// Issue #46: merging must not change what Quint finds. Route and Follow
/// translate with and without merging; every property about them gets the
/// same verdict on both models.
#[test]
fn merging_effects_does_not_change_quint_verdicts() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = [
        "routeOk",
        "followOk",
        "noRouteA",
        "noRouteNotA",
        "noRouteB",
        "noRouteNotB",
        "noFollowA",
        "noFollowStale",
    ];
    let merged = effects_verdicts(&quint, "diff-merged", false, &invs);
    let unmerged = effects_verdicts(&quint, "diff-unmerged", true, &invs);
    assert_eq!(merged, unmerged, "{invs:?}");
    assert_eq!(merged, [true, true, false, false, false, false, false, false], "{invs:?}");
}
