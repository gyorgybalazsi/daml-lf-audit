//! End-to-end checks against the sample DAR built with Daml SDK 3.7.1 and
//! the `damlc inspect` output captured on the same machine
//! (see samples/sdk-3.7.1/).

use dar_audit::archive::load_dalf;
use dar_audit::dar::read_dar;
use dar_audit::proto::daml_lf::{archive_payload, Archive, ArchivePayload};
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
    let out = Command::new(env!("CARGO_BIN_EXE_dar-audit"))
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
    let (_, out) = run(&["audit", "--json", dar.to_str().unwrap()]);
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
    let (code, _) = run(&["audit", "--fail-on", "high", sample_dar().to_str().unwrap()]);
    assert_eq!(code, 1);
    let (code, _) = run(&[
        "audit",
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
