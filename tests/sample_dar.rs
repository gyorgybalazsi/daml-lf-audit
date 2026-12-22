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
    // Issue #104: the same verdicts when every call that can be a `pure
    // def` is one (the hidden `--all-defs`), the signatories and
    // controllers that the authorization guards read included.
    let defs = root().join("target/vault-all-defs");
    std::fs::create_dir_all(&defs).unwrap();
    std::fs::copy(root().join("samples/vault/props.qnt"), defs.join("props.qnt")).unwrap();
    let out = defs.join("vault.qnt");
    let dar = vault_dar();
    let args = ["quint", "--multi-party", "--all-defs", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
    assert_eq!(run(&args).0, 0);
    let qnt = std::fs::read_to_string(&out).unwrap();
    // The defs themselves: a body that named other parties would pass the
    // verdicts below that only a too strict guard changes.
    assert!(qnt.contains("  pure def pd3_ctoParties(pd3_ctoParties_p0) = [pd3_ctoParties_p0]\n"), "{qnt}");
    assert!(qnt.contains("  pure def pd2_csignatory(pd2_csignatory_p0) = pd3_ctoParties(pd2_csignatory_p0.operator)\n"), "{qnt}");
    assert!(qnt.contains("pd2_csignatory(c1).foldl(Set(), (ps_1, p_2) => ps_1.union(Set(p_2))).subseteq(Set(actor, coActor))"), "{qnt}");
    for dir in [root().join("samples/vault"), defs] {
        let check = |variant: &str, inv: &str| {
            let out = Command::new(quint[0])
                .args(&quint[1..])
                .current_dir(&dir)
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
        assert!(r.contains("lastAction: \"Vault.Vault_Withdraw\""), "{dir:?} {r}");
        let r = check("AlwaysSplit", "neverEmptied");
        assert!(r.contains("[ok] No violation found"), "{dir:?} {r}");
        let r = check("NoArchive", "singleVault");
        assert!(
            r.contains("lastAction: \"VaultNoArchive.VaultNoArchive_Deposit\""),
            "{dir:?} {r}"
        );
    }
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
    // Sorting by a hash, or sorting contract ids, gives an unknown list
    // (sorting itself is translated, #70).
    let hash = "builtin SHA256_TEXT";
    let unknown = serde_json::json!([
        ["create Sealed", hash],
        ["Club.Archive", hash],
        ["Host.Archive", hash],
        ["Locker.ArchiveAny", "LESS_EQ on text, parties or structured values"],
        ["Locker.Pack", hash],
        ["Locker.TakeSmallest", hash],
        ["Locker.Unlock", hash],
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
    want.insert(4, budget.clone());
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
    // The creates and ArchiveAny take a list argument, so they are bounded
    // too (#58).
    assert_eq!(
        rep["bounded"],
        serde_json::json!(["create Bag", "create Book", "create Club", "create Host", "create Locker", "Locker.ArchiveAny", "Locker.Pack"])
    );
    // The hash comparison becomes an unknown condition.
    let unlock = action_block(&qnt, "Locker_Unlock");
    let b = any_bool(unlock);
    assert!(unlock.contains(&format!("{b},")));
    // `case shape of` on a recursive value: since #113 the type is unfolded
    // one level, so the case is decided by the constructor, in both modes.
    // One alternative creates a Payout, one does not. Merged (#46), the
    // Payout map is the one alternative's or the other's.
    let prune = action_block(&qnt, "Locker_Prune");
    assert!(
        prune.contains(" = if ((match x35.shape { | Shape_Leaf => true | _ => false })) (true, Set((Payout_acs, 0))) else { "),
        "{prune}"
    );
    assert!(prune.contains("Payout_acs' = j") && !prune.contains("nondet any"), "{prune}");
    // `case byHash amounts of`: the empty-list alternative aborts, the other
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

/// The point of --any-value: a property broken by choices the default drops
/// is violated once they are kept. Since #113 the default keeps one of them,
/// Prune, exactly, and finds the first two violations through it alone; the
/// third property allows Prune, so only the dropped choices break it. Runs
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
    // The choice that made the violating step.
    let culprit = |r: &str| {
        r.lines()
            .filter_map(|l| l.trim().strip_prefix("lastAction: "))
            .last()
            .map(|a| a.trim_end_matches(',').trim_matches('"').to_string())
            .unwrap_or_default()
    };
    // Since #113 Prune's `case` on the recursive `Shape` translates exactly,
    // so the default model finds both violations too, through Prune alone:
    // every other Locker choice that breaks them is still dropped there.
    for inv in ["onlyGuardianRemovesLocker", "payoutsAreSelfIssued"] {
        let r = check("approx.qnt", inv);
        assert!(r.contains(&format!("❌ {inv}")), "{r}");
        assert_eq!(culprit(&r), "Locker.Prune", "{r}");
    }
    let r = check("approx_any.qnt", "onlyGuardianRemovesLocker");
    assert!(r.contains("❌ onlyGuardianRemovesLocker"), "{r}");
    let c = culprit(&r);
    assert!(["Locker.Unlock", "Locker.TakeSmallest", "Locker.Prune"].contains(&c.as_str()), "{c}: {r}");
    let r = check("approx_any.qnt", "payoutsAreSelfIssued");
    assert!(r.contains("❌ payoutsAreSelfIssued"), "{r}");
    let c = culprit(&r);
    assert!(["Locker.TakeSmallest", "Locker.Prune"].contains(&c.as_str()), "{c}: {r}");
    // A property only the dropped choices break: it holds by default and
    // --any-value finds the violation.
    let inv = "onlyGuardianOrPruneRemovesLocker";
    let r = check("approx.qnt", inv);
    assert!(r.contains("[ok] No violation found"), "{r}");
    let r = check("approx_any.qnt", inv);
    assert!(r.contains(&format!("❌ {inv}")), "{r}");
    let c = culprit(&r);
    assert!(["Locker.Unlock", "Locker.TakeSmallest"].contains(&c.as_str()), "{c}: {r}");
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
    // Default: since #71 the unknown text is one of the model's strings,
    // and since #117 `splitOn` on it is a lookup in `STR_SPLIT`, a list of
    // the pieces. Tag counts them with a Quint `foldl` (exact); Claim's
    // recursive search is unrolled up to the list bound (bounded); Shared's
    // observers are an exact fold in `extraParties`'s `pure def`. Before
    // #117 Claim and Shared.Archive were dropped as `text concatenation of
    // symbolic text` (#109).
    let rep = report(&["quint", "--report", dar]);
    assert_eq!(dropped(&rep), vec![]);
    assert_eq!(paths_of(&rep, "Listing.Tag"), Some(1), "{rep}");
    assert_eq!(paths_of(&rep, "Listing.Claim"), Some(1), "{rep}");
    assert_eq!(paths_of(&rep, "Shared.Archive"), Some(1), "{rep}");
    assert!(paths_of(&rep, "Listing.Pick").is_some(), "{rep}");
    let bounded = rep["bounded"].as_array().unwrap();
    assert!(bounded.contains(&serde_json::json!("Listing.Claim")), "{rep}");
    assert!(!bounded.contains(&serde_json::json!("Shared.Archive")), "{rep}");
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
    // Default: Shared.Archive needs the stakeholders. Before #117 it was
    // dropped; now the observers are the pieces `STR_SPLIT` gives, in
    // `extraParties`'s `pure def` (#104).
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    let arch = action_block(&qnt, "Shared_Archive");
    assert!(arch.contains("_extraParties(Shared_acs.get(self).extra)"), "{arch}");
    let def = qnt.lines().find(|l| l.contains("pure def pd") && l.contains("_extraParties(")).unwrap_or_else(|| panic!("{qnt}"));
    assert!(def.contains(r#"strSplit(",", "#), "{def}");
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
            // Since #117 Claim's `splitOn` is a table lookup by default.
            "Listing.Claim default",
            "Listing.Pick --any-value",
            // Since #71 Pick runs `splitOn` on the code points by default.
            "Listing.Pick default",
            "Locker.Prune --any-value",
            // Since #113 a `case` on the recursive `Shape` translates.
            "Locker.Prune default",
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
    // Follow: the fork is written once (issue #100), as `r`, whose branch
    // that fetches ends in `(false, Set())` where the fetch's guards fail.
    // The guard on `ok = r._1` comes before `j` reads the note, so
    // `getOnlyElement` never meets the empty set.
    let follow = action_block(&qnt, "Hub_Follow");
    let r = follow.find("val r").expect(follow);
    let ok = follow.find("val ok").expect(follow);
    let j = follow.find("val j").expect(follow);
    let gate = follow[ok..j].lines().map(str::trim).find(|l| l.starts_with("ok")).unwrap();
    assert!(r < ok && ok < j && gate.ends_with(','), "{follow}");
    let one = follow[r..].lines().next().unwrap();
    assert!(one.contains(" else (false, Set())") && one.ends_with(" else (true, Set((0, 0)))"), "{one}");
    assert_eq!(follow.matches("Note_acs.get(").count(), 1, "{follow}");
    let tuple = follow[j..].lines().next().unwrap();
    assert!(tuple.ends_with("._2.getOnlyElement()"), "{tuple}");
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

fn show_dar() -> PathBuf {
    root().join("samples/show/lfaudit-show-1.0.0.dar")
}

/// Issue #50: `show` on an Int (INT64_TO_TEXT). On a known Int the text is
/// exact, signs and digits included, also through an `if`; on an unknown
/// Int (Unknown, Compare, and Mixed, whose `if` has one known side) the
/// choice is dropped by default and approximated with --any-value, where a
/// decision on the text (Compare) takes either branch. A shown Int used only
/// in a failure message is never computed, so Desk.Checked stays exact.
#[test]
fn show_on_an_int_is_exact_when_known() {
    let dar = show_dar();
    let dar = dar.to_str().unwrap();
    let def = report(&["quint", "--report", dar]);
    let unknown = |a: &str| serde_json::json!({"action": a, "reason": "text of an unknown Int"});
    assert_eq!(
        def["dropped"],
        serde_json::json!([unknown("Desk.Unknown"), unknown("Desk.Compare"), unknown("Desk.Mixed")])
    );
    for a in ["Desk.Known", "Desk.Checked"] {
        assert_eq!(paths_of(&def, a), Some(1), "{a} {def}");
    }
    let any = report(&["quint", "--report", "--any-value", dar]);
    assert_eq!(any["dropped"], serde_json::json!([]));
    let why = |a: &str| serde_json::json!({"action": a, "why": ["text of an unknown Int"]});
    assert_eq!(
        any["approximated"],
        serde_json::json!([why("Desk.Unknown"), why("Desk.Compare"), why("Desk.Mixed")])
    );
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    let known = action_block(&qnt, "Desk_Known");
    assert!(
        known.contains(r#"text: (if (a_flag) "k=7" else "k=-12"), meta: (if (a_flag) Map().put("k", "70") else Map().put("k", "-120"))"#),
        "{known}"
    );
    let checked = action_block(&qnt, "Desk_Checked");
    assert!(checked.contains("(a_n > 0),") && !checked.contains("any"), "{checked}");
    let (code, qnt) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    // Compare's `if` on the unknown text is a nondeterministic boolean, not
    // a comparison of a placeholder text that could decide it one way.
    let compare = action_block(&qnt, "Desk_Compare");
    assert!(compare.contains("if (anyb_") && !compare.contains("\"10\""), "{compare}");
    assert!(!action_block(&qnt, "Desk_Checked").contains("any"));
}

/// Issue #50: Quint's verdicts on the `show` fixture (samples/show/props.qnt)
/// with and without --any-value: the known texts are exact (knownOk), the
/// failure message does not stop Checked (checkedOk), and each witness is
/// violated, except that Unknown and Compare are unreachable where they are
/// dropped. Both of Compare's branches are reachable with --any-value.
#[test]
fn show_verdicts_pin_the_known_texts() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = [
        "knownOk", "checkedOk", "noKnown7", "noKnownMinus12", "noChecked", "noUnknown", "noTen",
        "noOther",
    ];
    for (tag, any) in [("default", false), ("any", true)] {
        let dir = root().join("target/show-test").join(tag);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(root().join("samples/show/props.qnt"), dir.join("props.qnt")).unwrap();
        let (dar, out) = (show_dar(), dir.join("show.qnt"));
        let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
        if any {
            args.push("--any-value");
        }
        assert_eq!(run(&args).0, 0);
        let held: Vec<bool> = invs
            .iter()
            .map(|inv| {
                let out = Command::new(quint[0])
                    .args(&quint[1..])
                    .current_dir(&dir)
                    .args(["run", "props.qnt", "--main=props"])
                    .arg(format!("--invariant={inv}"))
                    .args(["--max-steps=4", "--max-samples=5000", "--backend=typescript", "--seed=7"])
                    .output()
                    .unwrap();
                let r = String::from_utf8_lossy(&out.stdout).into_owned();
                let held = r.contains("[ok] No violation found");
                assert!(held || r.contains(&format!("❌ {inv}")), "{inv}: {r}");
                held
            })
            .collect();
        assert_eq!(held, [true, true, false, false, false, !any, !any, !any], "{tag} {invs:?}");
    }
}

fn unknown_lists_dar() -> PathBuf {
    root().join("samples/unknown-lists/lfaudit-unknown-lists-1.0.0.dar")
}

/// Issue #54: a loop whose update runs once per element of a list whose
/// length the evaluator cannot know (the ids read out of the recursive
/// `Val`). By default the choice is dropped, and the reason names the loop.
#[test]
fn a_loop_over_an_unknown_list_is_dropped_by_default_and_named() {
    let dar = unknown_lists_dar();
    let rep = report(&["quint", "--report", dar.to_str().unwrap()]);
    let lp = |a: &str| {
        serde_json::json!({"action": a, "reason": "update over a list of unknown length (recursive data type Val)"})
    };
    // Count's fold yields a plain value (a length), so it keeps the reason
    // the list is unknown.
    assert_eq!(
        rep["dropped"],
        serde_json::json!([
            {"action": "Desk.Count", "reason": "recursive data type Val"},
            lp("Desk.SweepK"),
            lp("Desk.SweepA"),
            lp("Desk.SweepAfter"),
            lp("Desk.Sweep"),
        ])
    );
    // Since #71 Split's `explode` of the argument is a list of unknown
    // length the model computes (`STR_CHARS`). Unrolled, its loop runs up
    // to the list bound and the action is bounded, not dropped; since #57
    // the loop is a Quint fold over the whole list, and nothing bounds it.
    assert!(!rep["bounded"].as_array().unwrap().contains(&serde_json::json!("Desk.Split")), "{rep}");
    assert_eq!(paths_of(&rep, "Desk.Split"), Some(1), "{rep}");
    let unrolled = report(&["quint", "--report", "--no-fold", dar.to_str().unwrap()]);
    assert!(unrolled["bounded"].as_array().unwrap().contains(&serde_json::json!("Desk.Split")), "{unrolled}");
    assert_eq!(rep["list_bounds"], serde_json::json!({"symbolic": 4, "values": 2, "unknown_loops": 2}));
}

/// Issue #58: an action whose choice argument or create payload holds a list
/// is picked from lists of at most 2 elements, so it is listed as bounded
/// even when no loop walks the list: `Desk.Flags` stores its `[Bool]` in a
/// `Note`, and `create Note` takes one. `Desk.Pick` loops over its list.
#[test]
fn a_list_argument_marks_the_action_bounded() {
    let dar = unknown_lists_dar();
    let dar = dar.to_str().unwrap();
    let rep = report(&["quint", "--report", dar]);
    // Desk.Split loops over the code points of its argument (#71), as a
    // fold since #57, so only `--no-fold` bounds it.
    assert_eq!(rep["bounded"], serde_json::json!(["create Note", "Desk.Pick", "Desk.Flags"]));
    let rep = report(&["quint", "--report", "--no-fold", dar]);
    assert_eq!(rep["bounded"], serde_json::json!(["create Note", "Desk.Split", "Desk.Pick", "Desk.Flags"]));
    let (code, def) = run(&["quint", dar]);
    assert_eq!(code, 0);
    assert!(def.contains("list arguments\n// longer than 2,"), "{def}");
    assert!(def.contains("// - create Note\n") && def.contains("// - Desk.Flags\n"), "{def}");
    // Under --max-list 0 every list argument is empty: still cut.
    let rep = report(&["quint", "--report", "--max-list", "0", dar]);
    let b = rep["bounded"].as_array().unwrap();
    assert!(b.contains(&serde_json::json!("Desk.Flags")), "{rep}");
}

/// Issue #54: with --any-value the loop runs 0 to N times (N = 2), picked by
/// N fresh booleans, and the action is listed as bounded. Count's length is
/// a plain value: it adds no branch. Since #113 `Val` is unfolded one level,
/// so `VList`'s payload is a list in Count's argument, which marks it bounded
/// (#58).
#[test]
fn any_value_runs_a_loop_over_an_unknown_list_up_to_the_bound() {
    let dar = unknown_lists_dar();
    let dar = dar.to_str().unwrap();
    let rep = report(&["quint", "--report", "--any-value", dar]);
    assert_eq!(rep["dropped"], serde_json::json!([]));
    let why = |a: &str| serde_json::json!({"action": a, "why": ["recursive data type Val"]});
    // Split's list comes from a builtin, with no `case` on an unknown value
    // that would record the reason first.
    assert_eq!(
        rep["approximated"],
        serde_json::json!([
            why("Desk.Count"),
            why("Desk.SweepK"),
            why("Desk.SweepA"),
            why("Desk.SweepAfter"),
            why("Desk.Sweep"),
            {"action": "Desk.Split", "why": ["builtin EXPLODE_TEXT"]},
        ])
    );
    assert_eq!(
        rep["bounded"],
        serde_json::json!(["create Note", "Desk.Count", "Desk.SweepK", "Desk.SweepA", "Desk.SweepAfter", "Desk.Sweep", "Desk.Split", "Desk.Pick", "Desk.Flags"])
    );
    // One path for `VCid` (`Val` is unfolded one level, #113), and for
    // `VList` the loop over its unknown list, 0 to 2 times.
    for a in ["Desk.Sweep", "Desk.SweepAfter", "Desk.SweepA", "Desk.SweepK"] {
        assert_eq!(paths_of(&rep, a), Some(4), "{a} {rep}");
    }
    let (code, qnt) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    // The booleans are counted in the text, which merging paths cannot change.
    for a in ["Desk_Sweep", "Desk_SweepAfter", "Desk_SweepA", "Desk_SweepK", "Desk_Split"] {
        assert_eq!(action_block(&qnt, a).matches("nondet anyb_").count(), 2, "{a}");
    }
    let count = action_block(&qnt, "Desk_Count");
    assert!(!count.contains("anyb") && count.contains("n: any"), "{count}");
}

/// Issue #54: `--max-list N` sets every list bound, and the report and the
/// model header state it.
#[test]
fn max_list_sets_every_list_bound() {
    let dar = unknown_lists_dar();
    let dar = dar.to_str().unwrap();
    let (code, def) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    assert!(def.contains("Nondeterministic lists have at most 2 elements") && !def.contains("--max-list"));
    assert!(def.contains("symbolic list longer than 4, list arguments\n// longer than 2, and unknown lists longer than 2"));
    assert!(def.contains("tuples(Set(true, false), Set(true, false)).map") && !def.contains("tuples(Set(true, false), Set(true, false), Set(true, false))"));

    let rep = report(&["quint", "--report", "--any-value", "--max-list", "3", dar]);
    assert_eq!(rep["list_bounds"], serde_json::json!({"symbolic": 3, "values": 3, "unknown_loops": 3}));
    // `ids v` is a `case` on `v` (#113 unfolds `Val`): one path for `VCid`,
    // and for `VList` a loop over an unknown list, 0 to 3 times.
    for a in ["Desk.Sweep", "Desk.SweepAfter", "Desk.SweepA"] {
        assert_eq!(paths_of(&rep, a), Some(5), "{a} {rep}");
    }
    let (code, qnt) = run(&["quint", "--any-value", "--max-list", "3", dar]);
    assert_eq!(code, 0);
    assert!(qnt.contains("// - --max-list 3: loops over list arguments are unrolled 3 deep"));
    assert!(qnt.contains("Nondeterministic lists have at most 3 elements"));
    assert!(qnt.contains("symbolic list longer than 3, list arguments\n// longer than 3, and unknown lists longer than 3"));
    assert_eq!(action_block(&qnt, "Desk_Sweep").matches("nondet anyb_").count(), 3);
    // A list in a contract (Note's flags): lists of up to 3 in its domain.
    assert!(qnt.contains("tuples(Set(true, false), Set(true, false), Set(true, false))"));
    // A loop over a list argument: a fold (#57), or with --no-fold unrolled
    // 3 deep.
    let pick = action_block(&qnt, "Desk_Pick");
    assert!(pick.contains(".foldl("), "{pick}");
    let (code, qnt) = run(&["quint", "--any-value", "--max-list", "3", "--no-fold", dar]);
    assert_eq!(code, 0);
    let pick = action_block(&qnt, "Desk_Pick");
    assert!(pick.contains("length() <= 3)") && pick.contains("length() == 2)"), "{pick}");

    // A domain too large to enumerate is picked element by element.
    let (code, qnt) = run(&["quint", "--max-list", "4", dar]);
    assert_eq!(code, 0);
    let pick = action_block(&qnt, "Desk_Pick");
    assert!(pick.contains("nondet a_cids__len = Set(0, 1, 2, 3, 4).oneOf()") && pick.contains("a_cids__3"), "{pick}");

    // 0: the empty list only, with no branch.
    let rep = report(&["quint", "--report", "--any-value", "--max-list", "0", dar]);
    assert_eq!(rep["dropped"], serde_json::json!([]));
    for a in ["Desk.Sweep", "Desk.Pick"] {
        assert_eq!(paths_of(&rep, a), Some(1), "{a} {rep}");
    }
    let (code, qnt) = run(&["quint", "--any-value", "--max-list", "0", dar]);
    assert_eq!(code, 0);
    assert!(!action_block(&qnt, "Desk_Sweep").contains("anyb"));

    // 16, the largest, is accepted; 17 is not.
    let rep = report(&["quint", "--report", "--any-value", "--max-list", "16", dar]);
    assert_eq!(rep["list_bounds"], serde_json::json!({"symbolic": 16, "values": 16, "unknown_loops": 16}));
    assert_eq!(paths_of(&rep, "Desk.Sweep"), Some(18), "{rep}");
    let (code, out) = run(&["quint", "--max-list", "17", dar]);
    assert_ne!(code, 0, "{out}");
}

/// Issue #54: Quint's verdicts on Desk.Sweep (samples/unknown-lists/props.qnt)
/// with --any-value: a sweep archives 0, 1 or 2 items, and 3 only with
/// --max-list 3.
#[test]
fn unknown_list_witnesses_follow_the_bound() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = ["noSweep0", "noSweep1", "noSweep2", "noSweep3"];
    for (tag, max) in [("default", None), ("max3", Some("3"))] {
        let dir = root().join("target/unknown-lists-test").join(tag);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(root().join("samples/unknown-lists/props.qnt"), dir.join("props.qnt")).unwrap();
        let (dar, out) = (unknown_lists_dar(), dir.join("unknown_lists.qnt"));
        let mut args = vec!["quint", dar.to_str().unwrap(), "--any-value", "-o", out.to_str().unwrap()];
        if let Some(n) = max {
            args.extend(["--max-list", n]);
        }
        assert_eq!(run(&args).0, 0);
        let held: Vec<bool> = invs
            .iter()
            .map(|inv| {
                let out = Command::new(quint[0])
                    .args(&quint[1..])
                    .current_dir(&dir)
                    .args(["run", "props.qnt", "--main=props", "--step=sweepStep"])
                    .arg(format!("--invariant={inv}"))
                    .args(["--max-steps=6", "--max-samples=5000", "--backend=typescript", "--seed=7"])
                    .output()
                    .unwrap();
                let r = String::from_utf8_lossy(&out.stdout).into_owned();
                let held = r.contains("[ok] No violation found");
                assert!(held || r.contains(&format!("❌ {inv}")), "{inv}: {r}");
                held
            })
            .collect();
        assert_eq!(held, [false, false, false, max.is_none()], "{tag} {invs:?}");
    }
}

fn sorting_dar() -> PathBuf {
    root().join("samples/sorting/lfaudit-sorting-1.0.0.dar")
}

/// Issue #70: every DA.List sort and dedup function translates on a list of
/// unknown length (a contract field), a known head in front of one, a
/// conditional list and a known-length list with symbolic elements. Sorting
/// contract ids stays dropped: the model has no order for them.
#[test]
fn sorting_choices_translate() {
    let dar = sorting_dar();
    let rep = report(&["quint", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    let dropped: Vec<(String, String)> = rep["dropped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["action"].as_str().unwrap().into(), a["reason"].as_str().unwrap().into()))
        .collect();
    // SortHuge's helper expression passes the size limit, and Wide's ensure
    // clause sorts a list too large to write out (the first sort of the
    // module), so both are translated again as before #70, where the
    // unknown-length sort stops them. The report names the limit the
    // helpers met, which is what keeps them out (#77).
    assert_eq!(
        dropped,
        [
            ("create Wide".to_string(), "expression too large".to_string()),
            ("Book.SortCids".to_string(), "LESS_EQ on text, parties or structured values".to_string()),
            ("Book.SortHuge".to_string(), "expression too large".to_string()),
        ]
    );
    for c in [
        "Sort", "DedupSort", "Dedup", "Unique", "SortBy", "DedupSortBy", "SortOn", "DedupOn",
        "DedupBy", "UniqueOn", "UniqueBy", "SortLegs", "SortTags", "SortPrefixed", "UniqueIf",
        "SortPair", "DedupPair", "UniquePair", "SortStrict",
    ] {
        assert_eq!(paths_of(&rep, &format!("Book.{c}")), Some(1), "Book.{c}: {rep}");
    }
    assert_eq!(paths_of(&rep, "Ring.SortRps"), Some(1), "{rep}");
    // A list of known length keeps it through the sort: the loop over the
    // five sorted numbers is exact, not bounded by --max-list.
    assert_eq!(paths_of(&rep, "Ring.SortFive"), Some(1), "{rep}");
    assert!(!rep["bounded"].as_array().unwrap().iter().any(|a| a == "Ring.SortFive"), "{rep}");
    // With --any-value the retry's unknown sorted list is any list, so
    // SortHuge is translated; without the retry it stays too large.
    let rep = report(&["quint", "--any-value", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    assert_eq!(paths_of(&rep, "Book.SortHuge"), Some(1), "{rep}");
    assert_eq!(paths_of(&rep, "create Wide"), Some(1), "{rep}");
}

/// Issue #70: party names must be ASCII, as Daml party ids are, because
/// `STR_RANK` orders parties by code point.
#[test]
fn non_ascii_party_names_are_refused() {
    let dar = sorting_dar();
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .args(["quint", dar.to_str().unwrap(), "--parties", "alice,b\u{f3}b", "-o", "/dev/null"])
        .output()
        .unwrap();
    assert_ne!(out.status.code(), Some(0));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("is not ASCII"), "{err}");
}

/// Issue #70: Quint's verdicts on the sorting fixture
/// (samples/sorting/props.qnt). `asDaml` checks every Book choice's result
/// against Daml's behaviour, with lists of up to three elements so that
/// keeping the first of `[a, b, a]` shows; `rpsAsDaml` checks Daml's merge
/// sort with a comparator that is not a total preorder, on lists of up to
/// four (where an insertion sort differs); `concreteAsDaml` is the
/// differential test, Daml's definitions run by the evaluator on concrete
/// lists against the helpers on the same lists.
#[test]
fn sorting_matches_daml() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let runs: [(&str, &[&str], &str, &str, &str); 2] = [
        ("book", &["--max-list", "3"], "bookStep", "asDaml", "300"),
        ("ring", &["--max-list", "4", "--amounts", "0,1,2"], "ringStep", "ringAsDaml", "100"),
    ];
    for (tag, opts, step, inv, samples) in runs {
        let dir = root().join("target/sorting-test").join(tag);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(root().join("samples/sorting/props.qnt"), dir.join("props.qnt")).unwrap();
        let (dar, out) = (sorting_dar(), dir.join("sorting.qnt"));
        let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
        args.extend(opts);
        assert_eq!(run(&args).0, 0);
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "props.qnt", "--main=props"])
            .arg(format!("--step={step}"))
            .arg(format!("--invariant={inv}"))
            .arg(format!("--max-samples={samples}"))
            .args(["--max-steps=20", "--backend=typescript", "--seed=7"])
            .output()
            .unwrap();
        let r = String::from_utf8_lossy(&out.stdout);
        assert!(r.contains("[ok] No violation found"), "{tag}: {r}");
    }
}

fn maporder_dar() -> PathBuf {
    root().join("samples/maporder/lfaudit-maporder-1.0.0.dar")
}

/// Issue #74: listing a map or a set translates for every key type the
/// model orders: parties, text, ints, an enum, a record, a variant with
/// arguments and an optional, through `DA.Map`, `DA.Set` and `DA.TextMap`,
/// and through a generic function of the fixture's own, and `Map.toList`
/// (#78, #34). Contract id keys
/// have no order in the model: dropped by default, approximated with
/// `--any-value`.
#[test]
fn map_order_choices_translate() {
    let dar = maporder_dar();
    let rep = report(&["quint", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    let dropped: Vec<(String, String)> = rep["dropped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| (a["action"].as_str().unwrap().into(), a["reason"].as_str().unwrap().into()))
        .collect();
    // Before #78 `Book.ToList` was dropped too: `Map.toList` zips the keys
    // and the values, two lists of unknown length.
    assert_eq!(dropped.len(), 1, "{rep}");
    assert_eq!(dropped[0].0, "Book.CidKeys");
    assert!(dropped[0].1.contains("contract ids"), "{}", dropped[0].1);
    for c in [
        "Keys", "Values", "ToList", "SetToList", "TextMapToList", "IntKeys", "Smallest", "FirstKey",
        "SideKeys", "LegKeys", "TagKeys", "OptKeys",
    ] {
        assert_eq!(paths_of(&rep, &format!("Book.{c}")), Some(1), "Book.{c}: {rep}");
    }
    // `DA.Set.toList` and `Map.toList` list the whole map through
    // `daMapPairs` (#34): before, Daml's `zip` was unrolled up to the list
    // bound, so these were bounded.
    let bounded = rep["bounded"].as_array().unwrap();
    for c in ["ToList", "SetToList", "Smallest", "LegKeys", "TagKeys"] {
        assert!(!bounded.iter().any(|b| b == &format!("Book.{c}")), "Book.{c}: {rep}");
    }
    let rep = report(&["quint", "--any-value", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    assert_eq!(paths_of(&rep, "Book.CidKeys"), Some(1), "{rep}");
    assert_eq!(paths_of(&rep, "Book.ToList"), Some(1), "{rep}");
    assert!(!rep["approximated"].as_array().unwrap().iter().any(|a| a["action"] == "Book.ToList"), "{rep}");
    assert!(rep["approximated"].as_array().unwrap().iter().any(|a| a["action"] == "Book.CidKeys"), "{rep}");
}

/// Issue #74: Quint's verdicts on the maporder fixture
/// (samples/maporder/props.qnt). `asDaml` checks every Book choice's result
/// against Daml's key order; the witnesses show that the runs reach lists
/// where Quint's own set order differs from Daml's. Issue #104: the same
/// verdicts with the package's own functions written as `pure def`s (the
/// default) and inlined (`--no-defs`).
#[test]
fn map_order_matches_daml() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let dir = root().join("target/maporder-test");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/maporder/props.qnt"), dir.join("props.qnt")).unwrap();
    let (dar, out) = (maporder_dar(), dir.join("maporder.qnt"));
    for flags in [&[][..], &["--no-defs"][..]] {
        let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
        args.extend(flags);
        assert_eq!(run(&args).0, 0);
        let qnt = std::fs::read_to_string(&out).unwrap();
        assert_eq!(qnt.contains("  pure def pd"), flags.is_empty(), "{flags:?}");
        for (inv, holds) in [("asDaml", true), ("noBothSides", false), ("noMixedLegs", false)] {
            let out = Command::new(quint[0])
                .args(&quint[1..])
                .current_dir(&dir)
                .args(["run", "props.qnt", "--main=props", "--step=bookStep"])
                .arg(format!("--invariant={inv}"))
                .args(["--max-samples=300", "--max-steps=20", "--backend=typescript", "--seed=7"])
                .output()
                .unwrap();
            let r = String::from_utf8_lossy(&out.stdout);
            assert_eq!(r.contains("[ok] No violation found"), holds, "{inv} {flags:?}: {r}");
            assert!(holds || r.contains("[violation]"), "{inv} {flags:?}: {r}");
        }
    }
}

fn quotes_dar() -> PathBuf {
    root().join("samples/quotes/lfaudit-quotes-1.0.0.dar")
}

/// Issue #73: Daml text with a double quote or a backslash gives a model
/// Quint parses, in both modes, holding each text in the documented form
/// (samples/quotes/props.qnt): a backslash as it is, a double quote as
/// U+E000 U+E001. Before #73 the model did not parse.
#[test]
fn text_with_quotes_parses() {
    let dar = quotes_dar();
    let rep = report(&["quint", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    for (mode, opts) in [("default", &[][..]), ("any", &["--any-value"][..])] {
        let dir = root().join("target/quotes-test").join(mode);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(root().join("samples/quotes/props.qnt"), dir.join("props.qnt")).unwrap();
        let out = dir.join("quotes.qnt");
        let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
        args.extend(opts);
        assert_eq!(run(&args).0, 0);
        for (inv, holds) in [("asDaml", true), ("noSorted", false)] {
            let out = Command::new(quint[0])
                .args(&quint[1..])
                .current_dir(&dir)
                .args(["run", "props.qnt", "--main=props", "--step=noteStep"])
                .arg(format!("--invariant={inv}"))
                .args(["--max-samples=100", "--max-steps=10", "--backend=typescript", "--seed=7"])
                .output()
                .unwrap();
            let r = String::from_utf8_lossy(&out.stdout);
            assert_eq!(r.contains("[ok] No violation found"), holds, "{mode} {inv}: {r}{}", String::from_utf8_lossy(&out.stderr));
        }
    }
}

fn text_dar() -> PathBuf {
    root().join("samples/text/lfaudit-text-1.0.0.dar")
}

/// Issue #71: DA.Text's functions built on EXPLODE_TEXT (`length`,
/// `isDigit`, `isAlphaNum`, `isPred`, `explode` itself) and text ordering
/// translate by default, on text from the ledger and on literals, without
/// approximation; Quint computes Daml's results for every text of the model
/// (samples/text/props.qnt), a non-ASCII one included, whose length in code
/// points differs from its length in bytes. With --any-value an exploded
/// unknown text stays an unknown value, as before #71, and so does
/// Measure's `text < "b"`, so Limit's length check takes both ways;
/// literals are still computed.
#[test]
fn text_functions_translate() {
    let dar = text_dar();
    let rep = report(&["quint", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    assert_eq!(rep["approximated"], serde_json::json!([]), "{rep}");
    for c in ["Measure", "Fixed", "Limit"] {
        assert_eq!(paths_of(&rep, &format!("Word.{c}")), Some(1), "Word.{c}: {rep}");
    }
    let rep = report(&["quint", "--any-value", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    assert_eq!(
        rep["approximated"],
        serde_json::json!([
            {"action": "Word.Measure", "why": ["builtin EXPLODE_TEXT", "LESS on text, parties or structured values"]},
            {"action": "Word.Limit", "why": ["builtin EXPLODE_TEXT"]}
        ]),
        "{rep}"
    );
    let (code, qnt) = run(&["quint", "--any-value", dar.to_str().unwrap()]);
    assert_eq!(code, 0);
    assert!(!qnt.contains("STR_CHARS"), "{qnt}");
    // Limit's length check is an unknown boolean: its failing branch stays.
    assert!(action_block(&qnt, "Word_Limit").contains("nondet anyb"), "{qnt}");
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let dir = root().join("target/text-test/default");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/text/props.qnt"), dir.join("props.qnt")).unwrap();
    let out = dir.join("text.qnt");
    // Rewrite's `n` must reach every text of `pick`.
    let args = vec!["quint", dar.to_str().unwrap(), "--amounts", "0,1,2,3,4,5", "-o", out.to_str().unwrap()];
    assert_eq!(run(&args).0, 0);
    for (inv, holds) in [("asDaml", true), ("noHello", false), ("noFixed", false), ("noLimit", false)] {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "props.qnt", "--main=props", "--step=wordStep"])
            .arg(format!("--invariant={inv}"))
            .args(["--max-samples=300", "--max-steps=8", "--backend=typescript", "--seed=7"])
            .output()
            .unwrap();
        let r = String::from_utf8_lossy(&out.stdout);
        let seen = if holds { r.contains("[ok] No violation found") } else { r.contains(&format!("❌ {inv}")) };
        assert!(seen, "{inv}: {r}{}", String::from_utf8_lossy(&out.stderr));
    }
}

fn joins_dar() -> PathBuf {
    root().join("samples/joins/lfaudit-joins-1.0.0.dar")
}

/// Issue #87: forks whose branches return parts of different forms (a
/// Numeric literal against a fetched amount, `None` against `Some`, `[]`
/// against a longer list) now merge. Desk.Build falls from 2 paths to 1,
/// and because its list, built from a fetched note, is now one Quint
/// expression of unknown length, the loop over it is bounded and the choice
/// is listed so. Desk.Tally's summaries, written whole, grow past the
/// expression limit; it is translated again without such joins, with the 6
/// paths it had before #87. Desk.Apply returns a function on both branches,
/// which no Quint expression writes: its fork stays unmerged. With
/// `--max-list 3` Tally's summaries fit, and it falls from 4 paths (before
/// #87) to 2, one per class of list length. Those numbers are `--no-fold`'s:
/// since #57 Tally's and Build's loops are Quint folds, one path each, and
/// Build's loop, over a list of any length, is no longer bounded.
#[test]
fn joins_of_different_forms_merge_and_flag_lists() {
    let dar = joins_dar();
    let dar = dar.to_str().unwrap();
    for mode in [None, Some("--any-value")] {
        let with = |extra: &[&str]| {
            let mut args = vec!["quint", "--report"];
            args.extend(mode);
            args.extend(extra);
            args.push(dar);
            report(&args)
        };
        for extra in [&[][..], &["--no-merge"], &["--max-list", "3"]] {
            let folded = with(extra);
            assert_eq!(folded["dropped"], serde_json::json!([]), "{folded}");
            assert_eq!(folded["approximated"], serde_json::json!([]), "{folded}");
            assert_eq!(paths_of(&folded, "Desk.Tally"), Some(1), "{extra:?} {folded}");
            assert_eq!(folded["bounded"], serde_json::json!(["create TallyLog", "Desk.Tally"]), "{folded}");
        }
        let merged = with(&["--no-fold"]);
        assert_eq!(merged["dropped"], serde_json::json!([]), "{merged}");
        assert_eq!(merged["approximated"], serde_json::json!([]), "{merged}");
        assert_eq!(paths_of(&merged, "Desk.Tally"), Some(6), "{merged}");
        assert_eq!(paths_of(&merged, "Desk.Build"), Some(1), "{merged}");
        assert_eq!(paths_of(&merged, "Desk.Apply"), Some(2), "{merged}");
        assert_eq!(
            merged["bounded"],
            serde_json::json!(["create TallyLog", "Desk.Tally", "Desk.Build"]),
            "{merged}"
        );
        let unmerged = with(&["--no-fold", "--no-merge"]);
        assert_eq!(paths_of(&unmerged, "Desk.Tally"), Some(31), "{unmerged}");
        assert_eq!(paths_of(&unmerged, "Desk.Build"), Some(2), "{unmerged}");
        assert_eq!(paths_of(&unmerged, "Desk.Apply"), Some(2), "{unmerged}");
        // Unmerged, Build's list keeps its length: nothing bounds it.
        assert_eq!(unmerged["bounded"], serde_json::json!(["create TallyLog", "Desk.Tally"]), "{unmerged}");
        let (merged, unmerged) =
            (with(&["--no-fold", "--max-list", "3"]), with(&["--no-fold", "--max-list", "3", "--no-merge"]));
        assert_eq!(merged["dropped"], serde_json::json!([]), "{merged}");
        assert_eq!(paths_of(&merged, "Desk.Tally"), Some(2), "{merged}");
        assert_eq!(paths_of(&unmerged, "Desk.Tally"), Some(15), "{unmerged}");
    }
}

/// Runs `samples/joins/props.qnt` on the joins model, merged or not, and
/// returns whether each invariant held. Only when QUINT is set.
fn joins_verdicts(quint: &[&str], tag: &str, extra: &[&str], invs: &[&str]) -> Vec<bool> {
    let dir = root().join("target/joins-test").join(tag);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/joins/props.qnt"), dir.join("props.qnt")).unwrap();
    let (dar, out) = (joins_dar(), dir.join("joins.qnt"));
    let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
    args.extend(extra);
    assert_eq!(run(&args).0, 0);
    invs.iter()
        .map(|inv| {
            let out = Command::new(quint[0])
                .args(&quint[1..])
                .current_dir(&dir)
                .args(["run", "props.qnt", "--main=props"])
                .arg(format!("--invariant={inv}"))
                .args(["--max-steps=6", "--max-samples=20000", "--backend=typescript", "--seed=7"])
                .output()
                .unwrap();
            let r = String::from_utf8_lossy(&out.stdout).into_owned();
            let held = r.contains("[ok] No violation found");
            assert!(held || r.contains(&format!("❌ {inv}")), "{inv}: {r}");
            held
        })
        .collect()
}

/// Issue #87: the merged model computes what Daml does (tallyOk, buildOk
/// and applyOk restate the Daml over the logs and hold, on the joined
/// summaries, list, amount and Optional), every branch is reachable (each
/// no* witness is violated, including a Tally with two coins and a Build
/// that makes the longest list), and the verdicts equal the unmerged
/// model's. The models use `--max-list 3`, where Tally's summaries are
/// joined; at the default bound Quint typechecks the merged model for
/// minutes. `--any-value` checks the three properties only.
#[test]
fn joined_values_keep_daml_results_and_every_branch() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = [
        "tallyOk",
        "buildOk",
        "applyOk",
        "noCoinAndSkip",
        "noTwoCoins",
        "noFullBuild",
        "noEmptyBuild",
        "noApplyA",
    ];
    let want = [true, true, true, false, false, false, false, false];
    let short = ["--max-list", "3"];
    assert_eq!(joins_verdicts(&quint, "merged", &short, &invs), want, "{invs:?}");
    let unmerged = ["--max-list", "3", "--no-merge"];
    assert_eq!(joins_verdicts(&quint, "unmerged", &unmerged, &invs), want, "{invs:?}");
    let any = ["--max-list", "3", "--any-value"];
    assert_eq!(joins_verdicts(&quint, "any", &any, &["allOk"]), [true]);
}

fn order_dar() -> PathBuf {
    root().join("samples/order/lfaudit-order-1.0.0.dar")
}

/// Issue #95: a comparison is written by its Daml type, not by its
/// operands' Quint text. Grow compares a Decimal field read from an updated
/// record, which the model writes as a record expression
/// (`{ ...r, amount: x }.amount`); before #95 an operand starting with `{`
/// dropped the choice by default and approximated it with --any-value.
/// Check compares a Text field of an updated record: by default ranked by
/// `STR_RANK`, with --any-value an unknown value, as for any text. Quint
/// keeps Grow's check: no amount passes 100, and 100 is reached
/// (samples/order/props.qnt).
#[test]
fn comparisons_follow_the_daml_type() {
    let dar = order_dar();
    let rep = report(&["quint", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    assert_eq!(rep["approximated"], serde_json::json!([]), "{rep}");
    for c in ["Grow", "Check"] {
        assert_eq!(paths_of(&rep, &format!("Holding.{c}")), Some(1), "Holding.{c}: {rep}");
    }
    let (code, qnt) = run(&["quint", dar.to_str().unwrap()]);
    assert_eq!(code, 0);
    let grow = action_block(&qnt, "Holding_Grow");
    assert!(grow.contains("({ ...x3.info, amount: (x3.info.amount + a_d) }.amount <= 1000000000000)"), "{grow}");
    let check = action_block(&qnt, "Holding_Check");
    assert!(check.contains("(STR_RANK.get(a_note) <= STR_RANK.get(\"m\"))"), "{check}");
    let rep = report(&["quint", "--any-value", "--report", "-o", "/dev/null", dar.to_str().unwrap()]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    assert_eq!(
        rep["approximated"],
        serde_json::json!([
            {"action": "Holding.Check", "why": ["LESS_EQ on text, parties or structured values"]}
        ]),
        "{rep}"
    );
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let dir = root().join("target/order-test");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/order/props.qnt"), dir.join("props.qnt")).unwrap();
    let out = dir.join("order.qnt");
    let args = vec!["quint", dar.to_str().unwrap(), "--amounts", "0,50", "-o", out.to_str().unwrap()];
    assert_eq!(run(&args).0, 0);
    for (inv, holds) in [("atMost100", true), ("below100", false)] {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "props.qnt", "--main=props", "--step=holdingStep"])
            .arg(format!("--invariant={inv}"))
            .args(["--max-samples=300", "--max-steps=6", "--backend=typescript", "--seed=7"])
            .output()
            .unwrap();
        let r = String::from_utf8_lossy(&out.stdout);
        let seen = if holds { r.contains("[ok] No violation found") } else { r.contains(&format!("❌ {inv}")) };
        assert!(seen, "{inv}: {r}{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// Issue #104: writing the package's own functions as `pure def`s changes
/// no fixture's translation for the worse, in either mode: the same
/// actions are translated, dropped (for the same reasons) and approximated
/// (for the same reasons), and an action bounded with defs is bounded
/// without them. Maporder's SideKeys is bounded only without defs: inlined,
/// the loop over the keys of a map built from two `if`s (a list of unknown
/// length) is unrolled up to the list bound, while the def folds over the
/// whole list.
#[test]
fn pure_defs_lose_nothing_on_the_fixtures() {
    let mut dars = Vec::new();
    for dir in std::fs::read_dir(root().join("samples")).unwrap() {
        let dir = dir.unwrap().path();
        for f in std::fs::read_dir(&dir).unwrap() {
            let f = f.unwrap().path();
            if f.extension().is_some_and(|x| x == "dar") {
                dars.push(f);
            }
        }
    }
    assert!(dars.len() >= 15, "{dars:?}");
    let mut fewer_bounds = Vec::new();
    for dar in &dars {
        for mode in [&[][..], &["--any-value"][..]] {
            let rep = |defs: bool| {
                let mut args = vec!["quint", "--report", "-o", "/dev/null"];
                args.extend(mode);
                if !defs {
                    args.push("--no-defs");
                }
                args.push(dar.to_str().unwrap());
                report(&args)
            };
            let (with, without) = (rep(true), rep(false));
            assert_eq!(with["pure_defs"], true);
            assert_eq!(without["pure_defs"], false);
            for k in ["dropped", "approximated"] {
                assert_eq!(with[k], without[k], "{dar:?} {mode:?} {k}");
            }
            assert_eq!(actions(&with, "translated"), actions(&without, "translated"), "{dar:?} {mode:?}");
            let bounded = |r: &serde_json::Value| r["bounded"].as_array().unwrap().clone();
            let (b, nb) = (bounded(&with), bounded(&without));
            assert!(b.iter().all(|x| nb.contains(x)), "{dar:?} {mode:?}: {b:?} {nb:?}");
            for x in nb.iter().filter(|x| !b.contains(x)) {
                fewer_bounds.push(format!("{} {mode:?} {x}", dar.file_name().unwrap().to_string_lossy()));
            }
        }
    }
    assert_eq!(
        fewer_bounds,
        [
            "lfaudit-maporder-1.0.0.dar [] \"Book.SideKeys\"",
            "lfaudit-maporder-1.0.0.dar [\"--any-value\"] \"Book.SideKeys\""
        ]
    );
    // A body that sorts or explodes a text records that for its action, so
    // it stays inlined: no def of the sorting and text fixtures, whose own
    // functions do both, calls a sort helper or `STR_CHARS`.
    for dar in ["samples/sorting/lfaudit-sorting-1.0.0.dar", "samples/text/lfaudit-text-1.0.0.dar"] {
        let (code, qnt) = run(&["quint", root().join(dar).to_str().unwrap()]);
        assert_eq!(code, 0);
        for d in qnt.lines().filter(|l| l.starts_with("  pure def pd")) {
            assert!(!d.contains("daSortBy") && !d.contains("STR_CHARS"), "{dar}: {d}");
        }
    }
}

/// Issue #105: paths that share their first steps are written as one tree.
/// Unmerged, Desk.Stamp has two paths that share the controller check and the
/// fetch, so the check is written once, followed by `any` over the two. The
/// verdicts are pinned by `merging_does_not_change_quint_verdicts` and
/// `merging_effects_does_not_change_quint_verdicts` (unmerged models
/// are trees too).
#[test]
fn paths_sharing_their_first_steps_are_one_tree() {
    let dir = root().join("target/paths-test/tree");
    std::fs::create_dir_all(&dir).unwrap();
    let (dar, out) = (paths_dar(), dir.join("paths.qnt"));
    let args = ["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap(), "--no-merge"];
    assert_eq!(run(&args).0, 0);
    let qnt = std::fs::read_to_string(&out).unwrap();
    let start = qnt.find("  action Desk_Stamp = {").unwrap();
    let stamp = &qnt[start..start + qnt[start..].find("\n  }\n").unwrap()];
    assert_eq!(stamp.matches("lastAction' = \"Desk.Stamp\"").count(), 2, "{stamp}");
    assert_eq!(stamp.matches("Set(x9.clerk).subseteq(Set(actor)),").count(), 1, "{stamp}");
    assert!(stamp.contains("Set(x9.clerk).subseteq(Set(actor)),\n          any {\n"), "{stamp}");
    // Paths whose first steps differ are grouped by their first step, and
    // each group shares again: SettleSmall's 8 paths write `a_express` 10
    // times and `(a_amount > 0)` twice (12 and 4 without the grouping).
    let start = qnt.find("  action Desk_SettleSmall = {").unwrap();
    let small = &qnt[start..start + qnt[start..].find("\n  }\n").unwrap()];
    assert_eq!(small.matches("lastAction' = \"Desk.SettleSmall\"").count(), 8, "{small}");
    assert_eq!(small.matches("a_express,").count(), 10, "{small}");
    assert_eq!(small.matches("(a_amount > 0),").count(), 2, "{small}");
}

fn forks_dar() -> PathBuf {
    root().join("samples/forks/lfaudit-forks-1.0.0.dar")
}

/// Issue #100, rows 2 and 3. Desk.Spend sums and subtracts sixteen joined
/// amounts: applying `+` and `-` once per branch of each operand made 2^16
/// results, and the choice was dropped; each joined operand is now one Quint
/// `if`, so the total is one expression, without a fork. Desk.Screen makes
/// 1100 checks on one unknown number; each fork's failing side aborts, so
/// only the passing side is a path. Counting every fork toward the limit
/// (16 × 64) dropped it as "more than 64 paths"; only forks that keep both
/// sides count now, and it translates with one path. Both in both modes.
#[test]
fn joined_chains_and_one_sided_forks_translate() {
    let dar = forks_dar();
    let dar = dar.to_str().unwrap();
    for mode in [&[][..], &["--any-value"][..]] {
        let mut args = vec!["quint", "--report"];
        args.extend_from_slice(mode);
        args.push(dar);
        let rep = report(&args);
        assert_eq!(rep["dropped"], serde_json::json!([]), "{mode:?} {rep}");
        assert_eq!(paths_of(&rep, "Desk.Spend"), Some(1), "{mode:?} {rep}");
        assert_eq!(paths_of(&rep, "Desk.Screen"), Some(1), "{mode:?} {rep}");
    }
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    let spend = action_block(&qnt, "Desk_Spend");
    // One `if` per operand: 16 of them, in one expression.
    assert_eq!(spend.matches("(if (a_flags_f").count(), 16, "{spend}");
    let screen = action_block(&qnt, "Desk_Screen");
    assert_eq!(screen.matches("not((a_n == ").count(), 1100, "{screen}");
}

fn implode_dar() -> PathBuf {
    root().join("samples/implode/lfaudit-implode-1.0.0.dar")
}

/// Issue #109: IMPLODE_TEXT concatenates a known list of known texts
/// (Desk.Stamp's tag "lot-7/3", `intercalate`'s "a, b, c" and the empty
/// list's ""), where before it dropped the choice. A list with an unknown
/// text (Desk.Label), the pieces of an unknown text (Desk.Rejoin) and an
/// unknown text's code points (Desk.Echo, by default the model's table
/// entry, a list of unknown length) are concatenations Quint cannot write:
/// dropped by default and approximated with --any-value, as APPEND_TEXT is.
/// A failing element fails the implode (Desk.Boom keeps one path).
#[test]
fn implode_joins_known_texts() {
    let dar = implode_dar();
    let dar = dar.to_str().unwrap();
    let concat = "text concatenation of symbolic text";
    let rep = report(&["quint", "--report", dar]);
    let drop = |a: &str| serde_json::json!({"action": a, "reason": concat});
    assert_eq!(rep["dropped"], serde_json::json!([drop("Desk.Label"), drop("Desk.Rejoin"), drop("Desk.Echo")]), "{rep}");
    assert_eq!(paths_of(&rep, "Desk.Stamp"), Some(1), "{rep}");
    assert_eq!(paths_of(&rep, "Desk.Boom"), Some(1), "{rep}");
    let rep = report(&["quint", "--any-value", "--report", dar]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    assert_eq!(rep["approximated"][0], serde_json::json!({"action": "Desk.Label", "why": [concat]}), "{rep}");
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    let stamp = action_block(&qnt, "Desk_Stamp");
    assert!(stamp.contains(r#"tag: "lot-7/3", list: "a, b, c", n: a_n"#), "{stamp}");
    let boom = action_block(&qnt, "Desk_Boom");
    assert!(boom.contains("not(a_flag)") && boom.contains(r#"tag: "ok""#), "{boom}");
}

fn recursive_dar() -> PathBuf {
    root().join("samples/recursive/lfaudit-recursive-1.0.0.dar")
}

/// Issue #113: a recursive variant (`Val`, shaped like Splice's `AnyValue`)
/// is unfolded one level. A `case` on a value of the type translates
/// (Desk.Pay reads the party stored under "to"); a binder on a payload that
/// holds the type itself is an unknown value (First reads inside a `VList`);
/// building such a payload (Wrap) and the derived `==` (Same, which looks
/// inside lists) are not written. Dropped by default, approximated with
/// --any-value, as before for the whole type.
#[test]
fn recursive_variants_unfold_one_level() {
    let dar = recursive_dar();
    let dar = dar.to_str().unwrap();
    let rec = "recursive data type Val";
    let eq = "equality on values of the recursive data type Val";
    let dead = "a contract id of Anything, which no template implements inside the recursive data type Val";
    // Reading the unknown elements (First, Nested through the map arm, Opt
    // through the optional arm), building a payload that holds them (Wrap),
    // equality where they can sit (Same through EQUAL, SameList through
    // EQUAL_LIST, Look through a GenMap lookup on the recursive Key) and a
    // contract id nothing can have (Redeem) are refused.
    let expect = [
        ("Desk.First", rec),
        ("Desk.Wrap", rec),
        ("Desk.Same", eq),
        ("Desk.SameList", eq),
        ("Desk.Look", "equality on values of the recursive data type Key"),
        ("Desk.Nested", rec),
        ("Desk.Opt", rec),
        ("Desk.Redeem", dead),
    ];
    let rep = report(&["quint", "--report", dar]);
    let mut dropped: Vec<_> = expect.iter().map(|(a, r)| serde_json::json!({"action": a, "reason": r})).collect();
    let iface = serde_json::json!({"action": "Anything.Archive", "reason": "no template in the model implements this interface"});
    dropped.push(iface.clone());
    assert_eq!(rep["dropped"], serde_json::Value::Array(dropped), "{rep}");
    assert_eq!(paths_of(&rep, "Desk.Pay"), Some(1), "{rep}");
    // Building a payload with no placeholder in it translates.
    assert_eq!(paths_of(&rep, "Desk.Tag"), Some(1), "{rep}");
    let rep = report(&["quint", "--any-value", "--report", dar]);
    assert_eq!(rep["dropped"], serde_json::json!([iface]), "{rep}");
    let approx: Vec<_> = rep["approximated"].as_array().unwrap().iter().map(|a| a["action"].as_str().unwrap().to_string()).collect();
    assert_eq!(approx, expect.iter().map(|(a, _)| a.to_string()).collect::<Vec<_>>(), "{rep}");
    let first_why = |a: &str| rep["approximated"].as_array().unwrap().iter().find(|x| x["action"] == a).unwrap()["why"][0].clone();
    for (a, r) in expect {
        assert_eq!(first_why(a), r, "{a}: {rep}");
    }
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    // The payloads stay; only the list's elements are the placeholder.
    assert!(
        qnt.contains("type Val = | Val_VInt(int) | Val_VText(str) | Val_VParty(str) | Val_VList(List[str]) | Val_VMap((str -> str)) | Val_VOpt(Set[str]) | Val_VCid(int)"),
        "{qnt}"
    );
    let pay = action_block(&qnt, "Desk_Pay");
    assert!(pay.contains("Val_VParty("), "{pay}");
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let dir = root().join("target/recursive-test");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/recursive/props.qnt"), dir.join("props.qnt")).unwrap();
    let out = dir.join("recursive.qnt");
    // The context's keys range over the parties, so one of them is "to".
    // Both models: Pay is exact in each, and the approximated choices pay
    // no Slip through Pay.
    for any in [false, true] {
    let mut args = vec!["quint", dar, "--parties", "alice,to", "-o", out.to_str().unwrap()];
    if any {
        args.push("--any-value");
    }
    assert_eq!(run(&args).0, 0);
    for (inv, holds) in [("payGoesToTo", true), ("noPay", false)] {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "props.qnt", "--main=props"])
            .arg(format!("--invariant={inv}"))
            .args(["--max-samples=500", "--max-steps=4", "--backend=typescript", "--seed=7"])
            .output()
            .unwrap();
        let r = String::from_utf8_lossy(&out.stdout);
        let seen = if holds { r.contains("[ok] No violation found") } else { r.contains(&format!("❌ {inv}")) };
        assert!(seen, "{inv} (any-value {any}): {r}{}", String::from_utf8_lossy(&out.stderr));
    }
    }
}

fn split_dar() -> PathBuf {
    root().join("samples/split/lfaudit-split-1.0.0.dar")
}

/// Issue #117: by default `DA.Text.splitOn` with a known separator on a text
/// the model does not know (a contract field, so one of the model's
/// strings) is a lookup in `STR_SPLIT`, which holds Daml's pieces for every
/// model string with the separator; any other string is its own one piece.
/// Before, `splitOn` imploded slices of the text's code points, a
/// concatenation Quint cannot write, and Claim, ClaimKey and Touch were
/// dropped. The pieces are model strings, and a piece split again by
/// another separator has its own entry (ClaimKey: "&", then "="). An empty
/// separator runs Daml's definition, `[t]` (Whole). --any-value is as
/// before: no lookup, the three choices approximated.
#[test]
fn split_on_an_unknown_text_is_a_table_lookup() {
    let dar = split_dar();
    let dar = dar.to_str().unwrap();
    let rep = report(&["quint", "--report", dar]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    for a in ["Listing.Claim", "Listing.ClaimKey", "Listing.Whole", "Shared.Touch"] {
        assert_eq!(paths_of(&rep, a), Some(1), "{a}: {rep}");
    }
    // The lookup is exact: no list bound, no approximation.
    assert_eq!(rep["bounded"], serde_json::json!([]), "{rep}");
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    let table = qnt.lines().find(|l| l.contains("pure val STR_SPLIT")).unwrap_or_else(|| panic!("{qnt}"));
    for entry in [
        r#"(",", "silver,gold") -> ["silver", "gold"]"#,
        r#"(",", "alice,bob") -> ["alice", "bob"]"#,
        r#"("&", "j=silver&k=gold") -> ["j=silver", "k=gold"]"#,
        // The fixpoint: pieces of the "&" split, split on "=".
        r#"("=", "j=silver") -> ["j", "silver"]"#,
        r#"("=", "k=gold") -> ["k", "gold"]"#,
        // Daml's pieces at the ends: "," is a model string too.
        r#"(",", ",") -> ["", ""]"#,
    ] {
        assert!(table.contains(entry), "{entry}\n{table}");
    }
    // A string without the separator has no entry: it is one piece.
    assert!(!table.contains(r#"(",", "gold")"#), "{table}");
    assert!(qnt.contains("else [t]"), "{qnt}");
    // (That the pieces join `STR_RANK` and `STR_CHARS` is the unit test
    // `split_pieces_are_model_strings`: this model uses neither table.)
    // An empty separator is no lookup: Daml's `splitOn "" t = [t]`.
    assert!(!qnt.contains(r#"strSplit("""#), "{qnt}");
    let whole = action_block(&qnt, "Listing_Whole");
    assert!(whole.contains("count: 101 }"), "{whole}");
    // --any-value: as before #117.
    let rep = report(&["quint", "--any-value", "--report", dar]);
    assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
    let approx: Vec<_> = rep["approximated"].as_array().unwrap().iter().map(|a| a["action"].as_str().unwrap().to_string()).collect();
    assert_eq!(approx, ["Listing.Claim", "Listing.ClaimKey", "Shared.Touch"], "{rep}");
    let (code, qnt) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    assert!(!qnt.contains("strSplit") && !qnt.contains("STR_SPLIT"), "{qnt}");
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let dir = root().join("target/split-test");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/split/props.qnt"), dir.join("props.qnt")).unwrap();
    let out = dir.join("split.qnt");
    // Touch needs both of its controllers to submit.
    assert_eq!(run(&["quint", dar, "--multi-party", "-o", out.to_str().unwrap()]).0, 0);
    for (inv, holds) in [
        ("noTwoTags", false),
        ("noOneTag", false),
        ("noKeyClaim", false),
        ("noWhole", false),
        ("noShareTouch", false),
        ("onlyListedTouch", true),
    ] {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "props.qnt", "--main=props"])
            .arg(format!("--invariant={inv}"))
            .args(["--max-samples=2000", "--max-steps=4", "--backend=typescript", "--seed=7"])
            .output()
            .unwrap();
        let r = String::from_utf8_lossy(&out.stdout);
        let seen = if holds { r.contains("[ok] No violation found") } else { r.contains(&format!("❌ {inv}")) };
        assert!(seen, "{inv}: {r}{}", String::from_utf8_lossy(&out.stderr));
    }
}

fn ensure_dar() -> PathBuf {
    root().join("samples/ensure/lfaudit-ensure-1.0.0.dar")
}

/// Issue #34: a list field that a template's `ensure` requires to be empty
/// (on every way the `ensure` can hold) is `[]` on a contract read from the
/// ledger, so a loop of updates over it runs zero times: exact, where a
/// loop over a stored list is otherwise unrolled to the list bound and
/// marked bounded. Plan's `ensure` checks `null pending` in both branches
/// of a `case`; Loose's `null pending || flag` does not make the list
/// empty, and its loop stays bounded.
#[test]
fn ensure_makes_a_stored_list_empty() {
    let dar = ensure_dar();
    let dar = dar.to_str().unwrap();
    for any in [false, true] {
        let mut args = vec!["quint", "--report", dar];
        if any {
            args.push("--any-value");
        }
        let rep = report(&args);
        assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
        assert_eq!(rep["approximated"], serde_json::json!([]), "{rep}");
        // The exercised contract, the one an interface choice reads, and a
        // fetched one: each loop is over an empty list, one exact path.
        for a in ["Plan.Run", "Plan.HasPending.Flush", "Driver.RunFor"] {
            assert_eq!(paths_of(&rep, a), Some(1), "{a} (any {any}): {rep}");
        }
        // Only the creates pick their list argument from short lists.
        // Loose's loop is a fold over the whole list (#57); with
        // --no-fold it is unrolled to the bound.
        assert_eq!(rep["bounded"], serde_json::json!(["create Loose", "create Plan"]), "{rep}");
        args.push("--no-fold");
        let rep = report(&args);
        assert_eq!(rep["bounded"], serde_json::json!(["create Loose", "create Plan", "Loose.RunLoose"]), "{rep}");
    }
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    // No loop is written: the runs make no Note.
    for a in ["Plan_Run", "Plan_HasPending_Flush", "Driver_RunFor"] {
        let b = action_block(&qnt, a);
        assert!(b.contains("Note_acs' = Note_acs,") && b.contains("nextCid' = nextCid + 0,"), "{a}: {b}");
        assert!(!b.contains(".pending"), "{a}: {b}");
    }
    let b = action_block(&qnt, "Loose_RunLoose");
    assert!(b.contains(".pending.foldl("), "{b}");
    let (code, unrolled) = run(&["quint", "--no-fold", dar]);
    assert_eq!(code, 0);
    let b = action_block(&unrolled, "Loose_RunLoose");
    assert!(b.contains("pending.length() <= 4"), "{b}");
    // The create still checks the ensure: a Plan with items is never made.
    let create = action_block(&qnt, "create_Plan");
    assert!(create.contains(".pending.length() == 0"), "{create}");
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let dir = root().join("target/ensure-test");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/ensure/props.qnt"), dir.join("props.qnt")).unwrap();
    let out = dir.join("ensure.qnt");
    assert_eq!(run(&["quint", dar, "-o", out.to_str().unwrap()]).0, 0);
    for (inv, holds) in [
        ("planRunMakesNoNote", true),
        ("noPlanRun", false),
        ("noDriverRun", false),
        ("looseEmpty", false),
    ] {
        let out = Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "props.qnt", "--main=props"])
            .arg(format!("--invariant={inv}"))
            .args(["--max-samples=2000", "--max-steps=4", "--backend=typescript", "--seed=7"])
            .output()
            .unwrap();
        let r = String::from_utf8_lossy(&out.stdout);
        let seen = if holds { r.contains("[ok] No violation found") } else { r.contains(&format!("❌ {inv}")) };
        assert!(seen, "{inv}: {r}{}", String::from_utf8_lossy(&out.stderr));
    }
}

/// Issue #81: `lookupNByKey` compiles to Daml-LF's `QueryNByKey`, an update
/// applied to its count and key (`fetchByKey`'s `FetchByKey`, applied to the
/// key, takes the same arm; no fixture calls it). Contract keys are not modelled, so the
/// action is left out with a reason that names them, in both modes; a
/// choice without a key is translated.
#[test]
fn a_key_query_is_dropped_as_a_contract_key_update() {
    let dar = root().join("samples/keys/lfaudit-keys-1.0.0.dar");
    let dar = dar.to_str().unwrap();
    for any in [false, true] {
        let mut args = vec!["quint", "--report", dar];
        if any {
            args.push("--any-value");
        }
        let rep = report(&args);
        assert_eq!(
            rep["dropped"],
            serde_json::json!([{"action": "Desk.Sum", "reason": "contract key updates"}]),
            "any {any}: {rep}"
        );
        assert_eq!(rep["approximated"], serde_json::json!([]), "{rep}");
        assert_eq!(paths_of(&rep, "Desk.Plain"), Some(1), "{rep}");
    }
}

fn loops_dar() -> PathBuf {
    root().join("samples/loops/lfaudit-loops-1.0.0.dar")
}

/// Issue #57: every loop of the loops fixture whose step changes the ledger
/// is one Quint `foldl`, so each Desk choice has one path: `mapA_`, `forA_`,
/// `mapA`, `forA`, `foldlA` and `foldrA`, a step whose `if` creates two
/// contracts or one (Mint), a check that can fail at any element (Total),
/// and a step that exercises through an interface with two implementers
/// (Poke, Alert), a step that reads a contract named outside the loop
/// (Recheck), a `case` of three constructors (Sort), and a loop inside the
/// step, alone (Nest) or in one branch of an `if` (NestIf). Unrolled
/// (`--no-fold`), Poke has one path per implementer and length, 31 at the
/// default bound. Hash's step checks a hash, an unknown value: it is
/// dropped by default and, with `--any-value`, whose forks on unknown
/// values a fold cannot hold, unrolled (and merged to one path).
#[test]
fn loops_fold_to_one_path() {
    let dar = loops_dar();
    let dar = dar.to_str().unwrap();
    let choices =
        ["Burn", "Mint", "Issue", "Read", "Total", "Chain", "Poke", "Stack", "Alert", "Recheck", "Sort", "Nest", "NestIf"];
    let hash = serde_json::json!([{"action": "Desk.Hash", "reason": "builtin SHA256_TEXT"}]);
    let hash_any = serde_json::json!([{"action": "Desk.Hash", "why": ["builtin SHA256_TEXT"]}]);
    for mode in [None, Some("--any-value")] {
        let mut args = vec!["quint", "--report"];
        args.extend(mode);
        args.push(dar);
        let rep = report(&args);
        assert_eq!(rep["fold_loops"], serde_json::json!(true), "{rep}");
        if mode.is_none() {
            assert_eq!(rep["dropped"], hash, "{rep}");
            assert_eq!(rep["approximated"], serde_json::json!([]), "{rep}");
        } else {
            assert_eq!(rep["dropped"], serde_json::json!([]), "{rep}");
            assert_eq!(rep["approximated"], hash_any, "{rep}");
        }
        for c in choices {
            assert_eq!(paths_of(&rep, &format!("Desk.{c}")), Some(1), "{c} {rep}");
        }
        args.insert(2, "--no-fold");
        let rep = report(&args);
        assert_eq!(rep["fold_loops"], serde_json::json!(false), "{rep}");
        assert_eq!(paths_of(&rep, "Desk.Poke"), Some(31), "{rep}");
    }
    // Hash, with --any-value: its loop is unrolled, not folded.
    let (code, qnt) = run(&["quint", "--any-value", dar]);
    assert_eq!(code, 0);
    let b = action_block(&qnt, "Desk_Hash");
    assert!(!b.contains("{ ok: true, m") && b.contains("nondet anyb_"), "{b}");
    // Without merging, Mint's and Sort's steps part at a condition and still
    // fold; unrolled, Sort passes 64 paths.
    let rep = report(&["quint", "--report", "--no-merge", dar]);
    for c in ["Mint", "Sort", "Poke"] {
        assert_eq!(paths_of(&rep, &format!("Desk.{c}")), Some(1), "{c} {rep}");
    }
    let rep = report(&["quint", "--report", "--no-merge", "--no-fold", dar]);
    assert_eq!(paths_of(&rep, "Desk.Mint"), Some(31), "{rep}");
    let (code, qnt) = run(&["quint", dar]);
    assert_eq!(code, 0);
    for c in choices {
        let b = action_block(&qnt, &format!("Desk_{c}"));
        let folds = if c.starts_with("Nest") { 2 } else { 1 };
        assert_eq!(b.matches(".foldl({ ok: true").count(), folds, "{c}: {b}");
    }
    // The outer fold of Nest counts the inner fold's creates: its record's
    // `n` is the next id after the step, less the next id before the loop.
    let nest = action_block(&qnt, "Desk_Nest");
    assert!(nest.contains(".n) + 0) - (nextCid + 0)"), "{nest}");
    // Recheck reads `t` in the loop and after it: the check that the
    // submitter sees `t` is written in both places, because the loop may
    // run no step.
    let b = action_block(&qnt, "Desk_Recheck");
    assert_eq!(b.matches("(DISCLOSED or a_t >= nextCid or ").count(), 2, "{b}");
    // foldrA visits the list from its end.
    let chain = action_block(&qnt, "Desk_Chain");
    assert!(chain.contains("range(0, a_amounts.length()).foldl(") && chain.contains(".length() - 1 - i_"), "{chain}");
    let (code, qnt) = run(&["quint", "--no-fold", dar]);
    assert_eq!(code, 0);
    assert!(!qnt.contains("{ ok: true, m"), "{qnt}");
}

/// Runs `samples/loops/props.qnt` on the loops model, folded or not, and
/// returns whether each invariant held. Only when QUINT is set.
fn loops_verdicts(quint: &[&str], tag: &str, extra: &[&str], invs: &[&str], run_args: &[&str]) -> Vec<bool> {
    let dir = root().join("target/loops-test").join(tag);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(root().join("samples/loops/props.qnt"), dir.join("props.qnt")).unwrap();
    let (dar, out) = (loops_dar(), dir.join("loops.qnt"));
    let mut args = vec!["quint", dar.to_str().unwrap(), "-o", out.to_str().unwrap()];
    args.extend(extra);
    assert_eq!(run(&args).0, 0);
    // Four invariants at a time: each is a separate Quint run.
    let mut held = Vec::new();
    for chunk in invs.chunks(4) {
        let runs: Vec<_> = chunk
            .iter()
            .map(|inv| {
                Command::new(quint[0])
                    .args(&quint[1..])
                    .current_dir(&dir)
                    .args(["run", "props.qnt", "--main=props"])
                    .arg(format!("--invariant={inv}"))
                    .args(run_args)
                    .args(["--backend=typescript", "--seed=7"])
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap()
            })
            .collect();
        for (inv, child) in chunk.iter().zip(runs) {
            let out = child.wait_with_output().unwrap();
            let r = String::from_utf8_lossy(&out.stdout).into_owned();
            let ok = r.contains("[ok] No violation found");
            assert!(ok || r.contains(&format!("❌ {inv}")), "{inv}: {r}");
            held.push(ok);
        }
    }
    held
}

/// Issue #57, criterion 3: the folded model computes what Daml does
/// (`allOk` restates Mint's pairs, Burn, Total's sum and cap over the tokens
/// its receipt lists, Chain's reverse order against its log, Issue's and
/// Read's results in order, the tokens of Nest's and NestIf's inner loops,
/// Sort and Hash),
/// every branch is reachable (each witness is violated), and
/// the verdicts equal the unrolled model's at `--max-list` 2 and 3. The
/// alarms need six elements; the next test checks them.
#[test]
fn folded_loops_keep_the_unrolled_verdicts() {
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let invs = [
        "allOk",
        "noIssueOfTwo",
        "noReadOfTwo",
        "noNestOfThree",
        "noNestIf",
        "noBigMint",
        "noSmallMint",
        "noTwoBurnt",
        "noBigReceipt",
        "noReceiptOfTwo",
        "noLongChain",
        "noPoke",
        "noCoinPing",
        "noTokenPing",
        "noBigSort",
    ];
    // Nest's and NestIf's nested folds are slow in Quint's TypeScript
    // simulator at --max-list 3 (`loopStep3` in props.qnt leaves them out).
    for (n, samples, step) in
        [("2", "--max-samples=3000", "--step=loopStep"), ("3", "--max-samples=5000", "--step=loopStep3")]
    {
        // Two elements make no chain of three links.
        let nest = n == "3";
        let want = [true, false, false, nest, nest, false, false, false, false, false, n == "2", false, false, false, false];
        let args = ["--max-steps=6", samples, step];
        let folded = loops_verdicts(&quint, &format!("fold{n}"), &["--max-list", n], &invs, &args);
        assert_eq!(folded, want, "--max-list {n} {invs:?}");
        let unrolled = loops_verdicts(&quint, &format!("nofold{n}"), &["--max-list", n, "--no-fold"], &invs, &args);
        assert_eq!(unrolled, want, "--max-list {n} --no-fold {invs:?}");
    }
    // Without merging, the folds of Mint and Sort chain one `val` per branch
    // of a condition.
    let args = ["--max-steps=6", "--max-samples=5000", "--step=loopStep3"];
    let invs = ["allOk", "noBigMint", "noSmallMint", "noBigSort"];
    let split = loops_verdicts(&quint, "nomerge", &["--max-list", "3", "--no-merge"], &invs, &args);
    assert_eq!(split, [true, false, false, false], "{invs:?}");
    // With --any-value Hash runs, each text's check its own unknown. Its
    // action exists only in that mode, so the run takes the model's whole
    // step, at --max-list 2.
    let invs = ["allOk", "noPartialHash"];
    let args = ["--max-steps=6", "--max-samples=5000"];
    let any = loops_verdicts(&quint, "any", &["--max-list", "2", "--any-value"], &invs, &args);
    assert_eq!(any, [true, false], "{invs:?}");
}

/// Issue #57, criterion 4: Desk.Alert's alarm needs six elements. With
/// `--max-list 7` the folded choice has one path and Quint finds the alarm;
/// unrolled, the choice has more than 64 paths and is dropped, so the
/// alarm is out of the model.
#[test]
fn an_alarm_past_five_elements_needs_the_fold() {
    let dar = loops_dar();
    let dar = dar.to_str().unwrap();
    let rep = report(&["quint", "--report", "--max-list", "7", dar]);
    assert_eq!(paths_of(&rep, "Desk.Alert"), Some(1), "{rep}");
    let rep = report(&["quint", "--report", "--max-list", "7", "--no-fold", dar]);
    assert!(
        rep["dropped"].as_array().unwrap().contains(&serde_json::json!({"action": "Desk.Alert", "reason": "more than 64 paths"})),
        "{rep}"
    );
    let Ok(quint) = std::env::var("QUINT") else {
        eprintln!("QUINT not set; skipping");
        return;
    };
    let quint: Vec<&str> = quint.split_whitespace().collect();
    let narrow = ["--step=alertStep", "--max-steps=3", "--max-samples=2000"];
    let folded = loops_verdicts(&quint, "fold7", &["--max-list", "7"], &["noAlert"], &narrow);
    assert_eq!(folded, [false]);
}

fn lean(args: &[&str], dir: &Path) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .arg("lean")
        .arg(sample_dar())
        .args(args)
        .arg("--out")
        .arg(dir)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr),
    )
}

/// `lfaudit lean` writes the model with its domains as `const`s and the
/// theorems in samples/lean/, which `just lean` checks with Lean (Iou.Split:
/// every theorem proved; SloppyIou.Merge: SloppyIou's per-issuer sum and the
/// range stay open, because Merge breaks them).
#[test]
fn lean_writes_the_theorems_that_just_lean_checks() {
    let dir = std::env::temp_dir().join(format!("lean-{}", std::process::id()));
    for (choice, file) in [("Iou.Split", "Iou_Split.lean"), ("SloppyIou.Merge", "SloppyIou_Merge.lean")] {
        let (code, out) = lean(&[choice, "--by", "issuer"], &dir);
        assert_eq!(code, 0, "{out}");
        for f in [file, "dar_audit_sample.qnt"] {
            let got = std::fs::read_to_string(dir.join(f)).unwrap();
            let want = std::fs::read_to_string(root().join("samples/lean").join(f)).unwrap();
            assert!(got == want, "{f} differs from samples/lean/{f}; regenerate it with `lfaudit lean`");
        }
    }
    let lean_text = std::fs::read_to_string(dir.join("Iou_Split.lean")).unwrap();
    assert!(lean_text.contains("theorem Iou_Split_conserves_Iou_amount_by_issuer"));
    assert!(lean_text.contains("guard_hyp ha : \"Iou.Split\" = \"Iou.Split\""));
    let model = std::fs::read_to_string(dir.join("dar_audit_sample.qnt")).unwrap();
    assert!(model.contains("  const PARTIES: Set[str]\n") && !model.contains("pure val PARTIES"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn lean_refuses_what_it_cannot_state() {
    let dir = std::env::temp_dir().join(format!("lean-no-{}", std::process::id()));
    for (args, msg) in [
        (&["Iou.Nope"][..], "no action Iou.Nope in the model"),
        (&["create Iou"][..], "create Iou is a create, not a choice"),
        (&["Iou.Split", "--by", "amount"][..], "no Party or Text field amount"),
        (&["Iou.Transfer", "--conserve", "owner"][..], "no template has a Numeric or Int field owner"),
        (&["Iou.Split", "--conserve", "owner"][..], "no template has a Numeric or Int field owner"),
    ] {
        let (code, out) = lean(args, &dir);
        assert_ne!(code, 0, "{args:?}: {out}");
        assert!(out.contains(msg), "{args:?}: {out}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

fn lean_on(dar: &Path, args: &[&str], dir: &Path) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .arg("lean")
        .arg(dar)
        .args(args)
        .arg("--out")
        .arg(dir)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// The caveats: a Bounded choice, a template with no Numeric field, Int64
/// ranges, numbers nested in other fields, several Numeric fields, and a
/// model that orders text through its string table.
#[test]
fn lean_states_its_caveats() {
    let dir = std::env::temp_dir().join(format!("lean-caveats-{}", std::process::id()));
    // Desk.Mint creates Tokens: Desk has no number, Token has `amount`.
    let (code, so, se) = lean_on(&root().join("samples/loops/lfaudit-loops-1.0.0.dar"), &["Desk.Mint", "--conserve", "amount"], &dir);
    assert_eq!(code, 0, "{se}");
    assert!(se.contains("note: Desk.Mint is Bounded"), "{se}");
    assert!(so.contains("Desk_Mint_conserves_Token_amount"), "{so}");
    let lean = std::fs::read_to_string(dir.join("Desk_Mint.lean")).unwrap();
    assert!(lean.contains("* Desk.Mint is Bounded"), "the note is in the Lean file too");
    // Payout's amount is an Int64: no conservation by default, an Int64 range.
    let (code, so, se) = lean_on(&approx_dar(), &["Payout.Archive"], &dir);
    assert_eq!(code, 0, "{se}");
    assert!(se.contains("template Payout has no Numeric field: no conservation theorem"), "{se}");
    assert!(!so.contains("_conserves_"), "{so}");
    assert!(se.contains("Bag.items is not a top-level Numeric or Int field"), "{se}");
    let lean = std::fs::read_to_string(dir.join("Payout_Archive.lean")).unwrap();
    assert!(lean.contains("-9223372036854775808 ≤ (Quint.Map.get s.Payout_acs k).amount ∧ (Quint.Map.get s.Payout_acs k).amount ≤ 9223372036854775807"));
    let (code, _, se) = lean_on(&approx_dar(), &["Payout.Archive", "--by", "owner"], &dir);
    assert_ne!(code, 0);
    assert!(se.contains("--by needs a field to conserve"), "{se}");
    let (code, _, se) = lean_on(&approx_dar(), &["Locker.Unlock", "--any-value"], &dir);
    assert_eq!(code, 0, "{se}");
    assert!(se.contains("note: Locker.Unlock has approximated values (--any-value: builtin SHA256_TEXT)"), "{se}");
    // The vault's Vault has two Numeric fields.
    let (code, so, se) = lean_on(&vault_dar(), &["Vault.Vault_Deposit"], &dir);
    assert_eq!(code, 0, "{se}");
    assert!(se.contains("has several Numeric fields"), "{se}");
    assert!(!so.contains("_conserves_"), "{so}");
    // Sorting by party name goes through STR_RANK.
    let (code, _, se) = lean_on(&root().join("samples/sorting/lfaudit-sorting-1.0.0.dar"), &["Book.Sort"], &dir);
    assert_ne!(code, 0);
    assert!(se.contains("table of literal strings (STR_RANK.get)"), "{se}");
    // splitOn goes through strSplit, with no STR_RANK in the model.
    let (code, _, se) = lean_on(&root().join("samples/split/lfaudit-split-1.0.0.dar"), &["Desk.Offer"], &dir);
    assert_ne!(code, 0);
    assert!(se.contains("table of literal strings (strSplit)"), "{se}");
    // --multi-party reaches the model: the vault's Deposit has two controllers.
    let single = std::fs::read_to_string(dir.join("lfaudit_vault.qnt")).unwrap();
    let (code, _, se) = lean_on(&vault_dar(), &["Vault.Vault_Deposit", "--multi-party"], &dir);
    assert_eq!(code, 0, "{se}");
    let multi = std::fs::read_to_string(dir.join("lfaudit_vault.qnt")).unwrap();
    assert!(!single.contains("lastActors") && multi.contains("lastActors"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #126: without ANTHROPIC_API_KEY, `--draft` says so and changes nothing.
#[test]
fn lean_draft_without_a_key_is_skipped() {
    let dir = std::env::temp_dir().join(format!("lean-draft-{}", std::process::id()));
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .args(["lean"])
        .arg(sample_dar())
        .args(["Iou.Split", "--by", "issuer", "--draft", "--out"])
        .arg(&dir)
        .env_remove("ANTHROPIC_API_KEY")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert!(err.contains("ANTHROPIC_API_KEY is not set: skipping Claude's proof drafts"), "{err}");
    let got = std::fs::read_to_string(dir.join("Iou_Split.lean")).unwrap();
    assert_eq!(got, std::fs::read_to_string(root().join("samples/lean/Iou_Split.lean")).unwrap());
    // With a key, a draft needs Lean to check it.
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .args(["lean"])
        .arg(sample_dar())
        .args(["Iou.Split", "--draft", "--out"])
        .arg(&dir)
        .env("ANTHROPIC_API_KEY", "sk-ant-test-not-a-key")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success());
    assert!(err.contains("--draft needs --check") && !err.contains("sk-ant-test"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #126: `--draft` end to end, with a stand-in for `lake` on PATH and for the
/// Claude API on a local port. Lean runs with `--json` and without the key;
/// the request carries it; an accepted draft is kept in its own file and
/// reported with its round and attempt.
#[cfg(unix)]
#[test]
fn lean_draft_checks_each_draft_alone_and_keeps_the_key_from_lean() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("lean-draft-e2e-{}", std::process::id()));
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    // A conservation proof (`grind [S_put, ...]`) is open, `exact good_tactic` proves it.
    let lake = format!(
        r#"#!/bin/sh
env > "{log}/env.$$"
echo "$@" >> "{log}/args"
for f; do :; done
grep -q sk-ant-e2e /proc/$PPID/environ 2>/dev/null && echo "$PPID" >> "{log}/leak"
[ -n "$FAKE_LEAN_EMPTY" ] && exit 1
awk -v q="'" '
/^theorem / {{ bad = 0 }}
/grind \[S_put/ {{ bad = 1 }}
/^#print axioms / {{
  ax = bad ? "[propext, sorryAx]" : "[propext]"
  printf "{{\"pos\":{{\"line\":%d,\"column\":0}},\"severity\":\"information\",\"data\":\"%sdar_audit_sample.%s%s depends on axioms: %s\"}}\n", NR, q, $3, q, ax
  bad = 0
}}' "$f"
"#,
        log = dir.display()
    );
    std::fs::write(bin.join("lake"), lake).unwrap();
    std::fs::set_permissions(bin.join("lake"), std::fs::Permissions::from_mode(0o755)).unwrap();
    // The Claude API: one answer for every request; records whether each
    // request carried the key.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let keys = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = keys.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut s = stream.unwrap();
            let mut buf = Vec::new();
            let mut byte = [0u8; 1];
            while !buf.ends_with(b"\r\n\r\n") {
                s.read_exact(&mut byte).unwrap();
                buf.push(byte[0]);
            }
            let head = String::from_utf8_lossy(&buf).to_lowercase();
            let len: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
                .unwrap_or(0);
            let mut body = vec![0u8; len];
            s.read_exact(&mut body).unwrap();
            seen.lock().unwrap().push(head.contains("x-api-key: sk-ant-e2e-not-a-key"));
            let reply = r#"{"model":"claude-opus-5-6","stop_reason":"end_turn","content":[{"type":"text","text":"```lean\nexact good_tactic\n```"}],"usage":{"input_tokens":5,"output_tokens":3}}"#;
            let _ = write!(s, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len());
        }
    });
    let out_dir = dir.join("out");
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .args(["lean"])
        .arg(sample_dar())
        .args(["Iou.Split", "--by", "issuer", "--draft", "--rounds", "1", "--out"])
        .arg(&out_dir)
        .arg("--check")
        .arg(&dir)
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
        .env("ANTHROPIC_API_KEY", "sk-ant-e2e-not-a-key")
        .env("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}"))
        .env_remove("HTTPS_PROXY")
        .env_remove("HTTP_PROXY")
        .env_remove("https_proxy")
        .env_remove("http_proxy")
        .env("NO_PROXY", "127.0.0.1")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    let drafted: Vec<&str> = stdout.lines().filter(|l| l.contains("(proved by Claude's draft, round 1, attempt 1)")).collect();
    assert_eq!(drafted.len(), 4, "the four conservation theorems:\n{stdout}\n{err}");
    assert!(stdout.lines().all(|l| l.starts_with("proved ")), "{stdout}");
    assert!(keys.lock().unwrap().len() == 4 && keys.lock().unwrap().iter().all(|k| *k), "{keys:?}");
    // One Lean run for the file and one per draft, each with --json, none
    // with an ANTHROPIC_ variable.
    let args = std::fs::read_to_string(dir.join("args")).unwrap();
    assert_eq!(args.lines().count(), 5, "{args}");
    assert!(args.lines().all(|l| l.starts_with("env lean --json /")), "{args}");
    let mut envs = 0;
    for e in std::fs::read_dir(&dir).unwrap() {
        let e = e.unwrap();
        if e.file_name().to_string_lossy().starts_with("env.") {
            envs += 1;
            let text = std::fs::read_to_string(e.path()).unwrap();
            assert!(!text.contains("ANTHROPIC_") && !text.contains("sk-ant-e2e"), "{text}");
        }
    }
    assert_eq!(envs, 5);
    // Nor can it read the key from lfaudit's own environment (Linux; root
    // reads every process's environment, so the check needs another user,
    // as on CI).
    let root_user = String::from_utf8_lossy(&Command::new("id").arg("-u").output().unwrap().stdout).trim() == "0";
    if root_user {
        eprintln!("running as root: not checking that Lean cannot read lfaudit's environment");
    }
    if cfg!(target_os = "linux") && !root_user {
        assert!(!dir.join("leak").exists(), "Lean read the key from /proc/<lfaudit>/environ");
    }
    // The generated file is unchanged; each accepted draft has a file of its
    // own that ends with its theorem.
    let generated = std::fs::read_to_string(out_dir.join("Iou_Split.lean")).unwrap();
    assert_eq!(generated, std::fs::read_to_string(root().join("samples/lean/Iou_Split.lean")).unwrap());
    let kept = std::fs::read_to_string(out_dir.join("Iou_Split.Iou_Split_conserves_Iou_amount.lean")).unwrap();
    assert!(kept.contains("exact good_tactic") && kept.ends_with("#print axioms Iou_Split_conserves_Iou_amount\n\nend dar_audit_sample\n"), "{kept}");
    assert!(!out_dir.join("Iou_Split.trial.lean").exists());
    assert!(err.contains("Claude (claude-opus-5-6): 20 input and 12 output tokens"), "{err}");
    // When Lean checks nothing (it could not load the model), no request is made.
    let out = Command::new(env!("CARGO_BIN_EXE_lfaudit"))
        .args(["lean"])
        .arg(sample_dar())
        .args(["Iou.Split", "--draft", "--out"])
        .arg(&out_dir)
        .arg("--check")
        .arg(&dir)
        .env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap()))
        .env("FAKE_LEAN_EMPTY", "1")
        .env("ANTHROPIC_API_KEY", "sk-ant-e2e-not-a-key")
        .env("ANTHROPIC_BASE_URL", format!("http://127.0.0.1:{port}"))
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && err.contains("no drafts, since Lean checked nothing"), "{err}");
    assert_eq!(keys.lock().unwrap().len(), 4);
    let _ = std::fs::remove_dir_all(&dir);
}
