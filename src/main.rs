use anyhow::{bail, Context, Result};
use archive::LoadedPackage;
use clap::{Parser, Subcommand};
use daml_lf_audit::{archive, audit, dar, lean, plain_lean, pretty, quint};
use std::path::{Path, PathBuf};

#[derive(Parser)]
#[command(
    about = "Decode Daml DAR/DALF files (Daml-LF 2) and run security checks on the compiled code"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List DAR contents, the manifest and every package with its id, LF version and hash check.
    Manifest { file: PathBuf },
    /// Pretty-print a package like `damlc inspect` does.
    Inspect {
        file: PathBuf,
        /// Package to print (name or id prefix); defaults to the DAR's main package.
        #[arg(long)]
        package: Option<String>,
        /// damlc detail level: -2 (no types), -1 (no package ids), 0 (default), 1 (with locations)
        #[arg(long, default_value_t = 0, allow_hyphen_values = true)]
        detail: i32,
        #[arg(long, default_value_t = 100)]
        width: usize,
    },
    /// Dump the raw decoded protobuf (interned indices and all) as JSON.
    Raw {
        file: PathBuf,
        #[arg(long)]
        package: Option<String>,
        /// Print the `Archive` envelope and `ArchivePayload` header only.
        #[arg(long)]
        envelope: bool,
    },
    /// Run the security checks on the main package of a DAR (or a single dalf).
    #[command(alias = "audit")]
    Check {
        file: PathBuf,
        /// Also audit dependency packages (not just the main one).
        #[arg(long)]
        all: bool,
        #[arg(long)]
        json: bool,
        /// Exit with status 1 if any finding is at least this severe
        /// (critical, high, medium, low, info). Useful in CI.
        #[arg(long)]
        fail_on: Option<String>,
    },
    /// Generate a Quint state machine (one action per create and per choice) from the main package.
    Quint {
        file: PathBuf,
        /// Party names the model ranges over.
        #[arg(long, value_delimiter = ',', default_value = "alice,bob,bank")]
        parties: Vec<String>,
        /// Values for Numeric/Int fields and arguments. Decimals such as
        /// 0.0000000001 are allowed; Int arguments take only the whole ones.
        #[arg(
            long,
            value_delimiter = ',',
            allow_hyphen_values = true,
            default_value = "0,10,100"
        )]
        amounts: Vec<String>,
        /// Let a transaction have a second submitter (`coActor`), so choices
        /// with two controllers can be exercised by two different parties.
        #[arg(long)]
        multi_party: bool,
        /// Replace values the evaluator cannot compute (hashes, text
        /// processing, recursive types, ...) by nondeterministic values
        /// instead of leaving the choice out. The model can then do more
        /// than the ledger, never less.
        #[arg(long)]
        any_value: bool,
        /// Keep both paths of every `if`/`case` in an update, instead of
        /// merging the two where each branch is one path with no unknown
        /// value and both return values Quint can write (for comparing models:
        /// for every choice both translate, both should allow the same
        /// transactions, up to the ids of new contracts).
        #[arg(long)]
        no_merge: bool,
        /// Unroll every update loop over a symbolic list to its list bound,
        /// instead of writing it as one Quint fold where its step allows
        /// (for comparing models: both should allow the same transactions
        /// up to the bound).
        #[arg(long)]
        no_fold: bool,
        /// Inline every function call, instead of writing calls of
        /// functions outside the Daml standard library as calls of Quint
        /// `pure def`s where it can (for comparing models: both should
        /// allow the same transactions).
        #[arg(long)]
        no_defs: bool,
        /// Tests only: write every call that can be a `pure def` as one.
        #[arg(long, hide = true)]
        all_defs: bool,
        /// Further DARs whose templates may implement the main package's
        /// interfaces (or interfaces it uses). Their templates join the
        /// model only as implementers and as templates those choices use.
        #[arg(long = "with", value_name = "DAR", value_delimiter = ',')]
        with: Vec<PathBuf>,
        /// The longest list the model considers, 0 to 16: loops over a list
        /// argument are unrolled this deep, nondeterministic lists hold at
        /// most this many elements, and a loop over a list whose length is
        /// unknown runs at most this many times. Without it these bounds are
        /// 4, 2 and 2. Longer lists are left out, and an action that cuts a
        /// loop, or whose choice argument or create payload holds a list, is
        /// listed as bounded.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=quint::MAX_LIST_FLAG as i64))]
        max_list: Option<u8>,
        /// Write the module here instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print a JSON coverage report (what was translated, what was dropped and why)
        /// instead of the module.
        #[arg(long)]
        report: bool,
    },
    /// Translate a DAR straight from Daml-LF into one plain Lean 4 file (#138):
    /// every type and value reached from the main package's templates, the
    /// ledger, and an operation per create, fetch and choice.
    PlainLean {
        file: PathBuf,
        /// The Lean file to write.
        #[arg(short, long)]
        out: PathBuf,
        /// Print the report (reach, builtins, unsupported constructs) as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Write Lean theorems about one choice (conservation, stored numbers in
    /// range), stated over Veil's embedding of the Quint model (#125).
    Lean {
        file: PathBuf,
        /// The choice, as the model names it: `Iou.Split` (or `Iou_Split`).
        choice: String,
        /// The field whose sum the choice should keep (default: the
        /// template's only Numeric field).
        #[arg(long)]
        conserve: Option<String>,
        /// Also state conservation per value of this Party or Text field.
        #[arg(long)]
        by: Option<String>,
        /// As for `lfaudit quint`.
        #[arg(long)]
        any_value: bool,
        /// As for `lfaudit quint`. Without it a choice with several
        /// controllers fires only when they are one party, and the theorems
        /// cover only that case.
        #[arg(long)]
        multi_party: bool,
        /// As for `lfaudit quint`.
        #[arg(long = "with", value_name = "DAR", value_delimiter = ',')]
        with: Vec<PathBuf>,
        /// As for `lfaudit quint`.
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=quint::MAX_LIST_FLAG as i64))]
        max_list: Option<u8>,
        /// Directory for the model (`<module>.qnt`) and the theorems (`<Action>.lean`).
        #[arg(short, long, default_value = ".")]
        out: PathBuf,
        /// A Veil workspace (from `quint veil status`): check the theorems
        /// there with `lake env lean` and report which are proved. Needs
        /// `lake` on PATH, and QUINT_BIN when `quint` is not on PATH.
        #[arg(long, value_name = "DIR")]
        check: Option<PathBuf>,
        /// With --check: ask Claude (the Messages API, key from
        /// ANTHROPIC_API_KEY) for proofs of the theorems left open, check
        /// each draft alone with Lean, and keep each one Lean accepts in
        /// `<Action>.<theorem>.lean`.
        /// Without a key this step is skipped.
        #[arg(long)]
        draft: bool,
        /// How many rounds of drafts (each a request per open theorem and one
        /// Lean run), sending Lean's errors back after each.
        #[arg(long, value_name = "N", default_value_t = 3, value_parser = clap::value_parser!(u8).range(1..=10))]
        rounds: u8,
    },
}

struct Loaded {
    dar: Option<dar::Dar>,
    pkgs: Vec<LoadedPackage>,
    main_id: String,
}

fn load(path: &Path) -> Result<Loaded> {
    let is_dalf = path.extension().map(|e| e == "dalf").unwrap_or(false);
    if is_dalf {
        let bytes = std::fs::read(path)?;
        let p = archive::load_dalf(&path.display().to_string(), &bytes)?;
        let id = p.id.clone();
        return Ok(Loaded {
            dar: None,
            pkgs: vec![p],
            main_id: id,
        });
    }
    let d = dar::read_dar(path)?;
    let mut pkgs = Vec::new();
    for (name, bytes) in &d.dalfs {
        match archive::load_dalf(name, bytes) {
            Ok(p) => pkgs.push(p),
            Err(e) => eprintln!("warning: {e:#}"),
        }
    }
    let main_id = match d.main_dalf() {
        Some(main) => pkgs
            .iter()
            .find(|p| p.source == main)
            .map(|p| p.id.clone())
            .with_context(|| format!("Main-Dalf {main} could not be decoded"))?,
        None => bail!("DAR manifest has no Main-Dalf"),
    };
    Ok(Loaded {
        dar: Some(d),
        pkgs,
        main_id,
    })
}

fn select<'a>(l: &'a Loaded, sel: &Option<String>) -> Result<&'a LoadedPackage> {
    match sel {
        None => Ok(l.pkgs.iter().find(|p| p.id == l.main_id).unwrap()),
        Some(s) => l
            .pkgs
            .iter()
            .find(|p| p.name() == *s || p.id.starts_with(s.as_str()))
            .with_context(|| format!("no package named or with id prefix {s}")),
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Manifest { file } => {
            let l = load(&file)?;
            if let Some(d) = &l.dar {
                println!("== manifest ==");
                for (k, v) in &d.manifest {
                    println!("{k}: {v}");
                }
                println!("\n== entries ==");
                for e in &d.entries {
                    println!("{:>9}  {:<10} {}", e.size, format!("{:?}", e.kind), e.name);
                }
            }
            println!("\n== packages ==");
            println!(
                "{:<64}  {:<6} {:<4} {:<9} {:>7}  name-version",
                "package id", "LF", "hash", "kind", "modules"
            );
            let mut pkgs: Vec<&LoadedPackage> = l.pkgs.iter().collect();
            pkgs.sort_by_key(|p| {
                (
                    p.id != l.main_id,
                    audit::is_sdk_package(&p.name()),
                    p.name(),
                )
            });
            for p in pkgs {
                let kind = if p.id == l.main_id {
                    "MAIN"
                } else if audit::is_sdk_package(&p.name()) {
                    "sdk"
                } else {
                    "THIRD-PTY"
                };
                println!(
                    "{:<64}  {:<6} {:<4} {:<9} {:>7}  {}-{}{}",
                    p.id,
                    p.lf_version(),
                    if p.hash_ok() { "ok" } else { "BAD" },
                    kind,
                    p.pkg.modules.len(),
                    p.name(),
                    p.version(),
                    p.upgrades()
                        .map(|u| format!(" (upgrades {u})"))
                        .unwrap_or_default()
                );
            }
        }
        Cmd::Inspect {
            file,
            package,
            detail,
            width,
        } => {
            let l = load(&file)?;
            let p = select(&l, &package)?;
            let pr = pretty::Printer { p, level: detail };
            println!("{}", pretty::Printer::render(pr.package(), width));
        }
        Cmd::Raw {
            file,
            package,
            envelope,
        } => {
            let l = load(&file)?;
            let p = select(&l, &package)?;
            if envelope {
                let v = serde_json::json!({
                    "Archive": {
                        "hash_function": "SHA256",
                        "hash": p.id,
                        "payload": format!("<{} bytes, sha256 = {}>", p.payload_size, p.computed_hash),
                    },
                    "ArchivePayload": {
                        "minor": p.payload.minor,
                        "patch": p.payload.patch,
                        "daml_lf_2": "<daml_lf_2.Package, see `raw` without --envelope>",
                    },
                    "Package (counts)": {
                        "modules": p.pkg.modules.len(),
                        "interned_strings": p.pkg.interned_strings.len(),
                        "interned_dotted_names": p.pkg.interned_dotted_names.len(),
                        "interned_types": p.pkg.interned_types.len(),
                        "interned_kinds": p.pkg.interned_kinds.len(),
                        "interned_exprs": p.pkg.interned_exprs.len(),
                    }
                });
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                println!("{}", serde_json::to_string_pretty(&p.pkg)?);
            }
        }
        Cmd::Check {
            file,
            all,
            json,
            fail_on,
        } => {
            let l = load(&file)?;
            let world = audit::World::new(&l.pkgs, &l.main_id);
            let mut findings = Vec::new();
            world.audit_dar(&mut findings);
            let mut summaries = Vec::new();
            for p in &l.pkgs {
                if p.id == l.main_id || (all && !audit::is_sdk_package(&p.name())) {
                    summaries.extend(world.audit_package(p, &mut findings));
                }
            }
            findings.sort_by(|a, b| (a.severity, &a.subject).cmp(&(b.severity, &b.subject)));
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"findings": findings, "choices": summaries})
                    )?
                );
            } else {
                println!("== choices and their ledger effects (transitive) ==");
                for s in &summaries {
                    println!(
                        "\n{}/{}  [{}]  {}",
                        s.template,
                        s.choice,
                        if s.consuming {
                            "consuming"
                        } else {
                            "NON-consuming"
                        },
                        s.location.clone().unwrap_or_default()
                    );
                    println!("  controller: {}", s.controllers.replace('\n', " "));
                    for (e, via) in &s.effects {
                        println!("  - {e}  [{via}]");
                    }
                }
                println!("\n== findings ==");
                for f in &findings {
                    println!(
                        "[{:?}] {} :: {}{}\n    {}",
                        f.severity,
                        f.rule,
                        f.subject,
                        f.location
                            .as_ref()
                            .map(|l| format!(" ({l})"))
                            .unwrap_or_default(),
                        f.message
                    );
                }
            }
            if let Some(level) = fail_on {
                let max = match level.to_lowercase().as_str() {
                    "critical" => audit::Severity::Critical,
                    "high" => audit::Severity::High,
                    "medium" => audit::Severity::Medium,
                    "low" => audit::Severity::Low,
                    "info" => audit::Severity::Info,
                    other => bail!("unknown severity {other}"),
                };
                if findings.iter().any(|f| f.severity <= max) {
                    std::process::exit(1);
                }
            }
        }
        Cmd::Quint {
            file,
            parties,
            amounts,
            multi_party,
            any_value,
            no_merge,
            no_fold,
            no_defs,
            all_defs,
            with,
            max_list,
            out,
            report,
        } => {
            let mut l = load(&file)?;
            let mut with_names = Vec::new();
            for f in &with {
                let extra = load(f)?;
                for p in extra.pkgs {
                    if !l.pkgs.iter().any(|q| q.id == p.id) {
                        l.pkgs.push(p);
                    }
                }
                with_names.push(
                    f.file_name()
                        .map(|f| f.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                );
            }
            let source = file
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default();
            // The evaluator recurses through daml-stdlib; give it a big stack.
            let res = std::thread::Builder::new()
                .stack_size(512 << 20)
                .spawn(move || {
                    let world = audit::World::new(&l.pkgs, &l.main_id);
                    let main = l
                        .pkgs
                        .iter()
                        .find(|p| p.id == l.main_id)
                        .expect("main package");
                    quint::generate(
                        &world,
                        main,
                        &quint::Options {
                            parties,
                            amounts,
                            source,
                            multi_party,
                            any_value,
                            with: with_names.clone(),
                            merge_paths: !no_merge,
                            fold_loops: !no_fold,
                            max_list: max_list.map(usize::from),
                            defs: !no_defs,
                            all_defs,
                        },
                    )
                    .map(|o| {
                        let b = quint::ListBounds::new(max_list.map(usize::from));
                        let rep = serde_json::json!({
                            "package": main.name(),
                            "version": main.version(),
                            "package_id": main.id,
                            "any_value": any_value,
                            "merge_paths": !no_merge,
                            "fold_loops": !no_fold,
                            "pure_defs": !no_defs,
                            "with": with_names,
                            "list_bounds": {
                                "symbolic": b.symbolic,
                                "values": b.values,
                                "unknown_loops": b.unknown_loops,
                            },
                            "imported_templates": o.imported,
                            "bounded": o.bounded,
                            "approximated": o.approximated.iter()
                                .map(|(a, w)| serde_json::json!({"action": a, "why": w}))
                                .collect::<Vec<_>>(),
                            "translated": o.translated.iter()
                                .map(|(a, n)| serde_json::json!({"action": a, "paths": n}))
                                .collect::<Vec<_>>(),
                            "dropped": o.skipped.iter()
                                .map(|(a, r)| serde_json::json!({"action": a, "reason": r}))
                                .collect::<Vec<_>>(),
                        });
                        (o.text, o.actions, o.skipped, rep)
                    })
                })?
                .join()
                .map_err(|_| anyhow::anyhow!("quint generator panicked"))?;
            let (text, actions, skipped, rep) = res.map_err(|e| anyhow::anyhow!(e))?;
            if report {
                println!("{}", serde_json::to_string_pretty(&rep)?);
                return Ok(());
            }
            match out {
                Some(path) => {
                    std::fs::write(&path, &text)?;
                    eprintln!(
                        "wrote {} ({} actions, {} not translated)",
                        path.display(),
                        actions.len(),
                        skipped.len()
                    );
                }
                None => print!("{text}"),
            }
            for (what, why) in &skipped {
                eprintln!("not translated: {what}: {why}");
            }
        }
        Cmd::PlainLean { file, out, json } => {
            let (lean, r) = plain_lean::translate(&file)?;
            std::fs::write(&out, &lean)?;
            let unsupported: usize = r.unsupported.values().sum();
            if json {
                let j = serde_json::json!({
                    "reached": r.reached,
                    "main": r.main,
                    "emitted": r.emitted,
                    "builtins": r.builtins,
                    "unsupported": r.unsupported,
                    "unsupported_total": unsupported,
                });
                println!("{}", serde_json::to_string_pretty(&j)?);
            } else {
                eprintln!("wrote {}", out.display());
                eprintln!("reached {} definitions ({} from the main package or template operations)", r.reached, r.main);
                eprintln!("unsupported: {unsupported}");
                for (k, n) in &r.unsupported {
                    eprintln!("  {n:>4}  {k}");
                }
            }
        }
        Cmd::Lean {
            file,
            choice,
            conserve,
            by,
            any_value,
            multi_party,
            with,
            max_list,
            out,
            check,
            draft,
            rounds,
        } => {
            let key = if draft {
                let k = daml_lf_audit::draft::ApiKey::from_env();
                match (&k, &check) {
                    (None, _) => eprintln!("note: {} is not set: skipping Claude's proof drafts", daml_lf_audit::draft::KEY_VAR),
                    (Some(_), None) => bail!("--draft needs --check: drafts are kept only when Lean accepts them"),
                    _ => {}
                }
                k
            } else {
                None
            };
            let mut l = load(&file)?;
            let mut with_names = Vec::new();
            for f in &with {
                let extra = load(f)?;
                for p in extra.pkgs {
                    if !l.pkgs.iter().any(|q| q.id == p.id) {
                        l.pkgs.push(p);
                    }
                }
                with_names.push(f.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
            }
            let source = file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let res = std::thread::Builder::new()
                .stack_size(512 << 20)
                .spawn(move || {
                    let world = audit::World::new(&l.pkgs, &l.main_id);
                    let main = l.pkgs.iter().find(|p| p.id == l.main_id).expect("main package");
                    let o = quint::generate(
                        &world,
                        main,
                        &quint::Options {
                            parties: ["alice", "bob", "bank"].map(String::from).to_vec(),
                            amounts: ["0", "10", "100"].map(String::from).to_vec(),
                            source,
                            multi_party,
                            any_value,
                            with: with_names,
                            merge_paths: true,
                            fold_loops: true,
                            max_list: max_list.map(usize::from),
                            defs: true,
                            all_defs: false,
                        },
                    )?;
                    let r = lean::render(&o, &lean::Options { choice, conserve, by })?;
                    Ok::<_, String>((o.module_name, r))
                })?
                .join()
                .map_err(|_| anyhow::anyhow!("quint generator panicked"))?;
            let (module, r) = res.map_err(|e| anyhow::anyhow!(e))?;
            std::fs::create_dir_all(&out)?;
            let model_path = out.join(&r.model_file);
            std::fs::write(&model_path, &r.model)?;
            let lean_path = out.join(format!("{}.lean", r.action));
            std::fs::write(&lean_path, &r.lean)?;
            eprintln!("wrote {} and {}", model_path.display(), lean_path.display());
            for n in &r.notes {
                eprintln!("note: {n}");
            }
            match check {
                None => {
                    for t in &r.theorems {
                        println!("{:<10} {:<48} {}", "unchecked", t.name, t.claim);
                    }
                }
                Some(ws) => {
                    // Lean runs with `--json`, one message per line, so a
                    // verdict is read from the message anchored at a
                    // theorem's own `#print axioms` line. Lean's environment
                    // holds no ANTHROPIC_ variable; with a key, on Linux,
                    // this process becomes non-dumpable, so a program a draft
                    // starts cannot read the key from /proc/<our pid>/environ.
                    // Other ways out (the user's files, the network) stay
                    // open: drafts are guarded, not sandboxed.
                    #[cfg(target_os = "linux")]
                    if key.is_some() {
                        // SAFETY: prctl with PR_SET_DUMPABLE takes plain integers
                        // and changes only this process's dumpable flag.
                        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
                            bail!("could not make lfaudit non-dumpable, so the key could leak to a draft: {}", std::io::Error::last_os_error());
                        }
                    }
                    let run_lean = |path: &Path| -> Result<String> {
                        let abs = std::fs::canonicalize(path)?;
                        let mut cmd = std::process::Command::new("lake");
                        cmd.args(["env", "lean", "--json"]).arg(&abs).current_dir(&ws);
                        for (k, _) in std::env::vars_os() {
                            if k.to_string_lossy().starts_with("ANTHROPIC_") {
                                cmd.env_remove(&k);
                            }
                        }
                        let o = cmd.output().with_context(|| format!("running lake in {}", ws.display()))?;
                        let json = String::from_utf8_lossy(&o.stdout).into_owned();
                        let mut text = lean::render_messages(&abs.display().to_string(), &json);
                        text.push_str(&String::from_utf8_lossy(&o.stderr));
                        std::fs::write(path.with_extension("out"), &text)?;
                        Ok(json)
                    };
                    let loaded = |json: &str| lean::messages(json).iter().any(|m| m.data.contains("depends on"));
                    let json = run_lean(&lean_path)?;
                    let auto = lean::verdicts(&module, &r.lean, &json, &r.theorems);
                    if !loaded(&json) {
                        eprintln!(
                            "Lean checked no theorem in {}: it could not load the model or the file; see {}",
                            lean_path.display(),
                            lean_path.with_extension("out").display()
                        );
                    }
                    let outcomes = match key {
                        Some(_) if !loaded(&json) => {
                            eprintln!("note: no drafts, since Lean checked nothing");
                            None
                        }
                        Some(key) if auto.iter().any(|(_, p)| !p) => {
                            let api = daml_lf_audit::draft::Claude::new(key, daml_lf_audit::draft::MODEL);
                            let trial_path = lean_path.with_extension("trial.lean");
                            let mut failed: Option<anyhow::Error> = None;
                            let (outcomes, (tokens_in, tokens_out)) = daml_lf_audit::draft::draft(
                                &api,
                                &module,
                                &r.model,
                                &r.lean,
                                &json,
                                &r.theorems,
                                rounds as usize,
                                &mut |trial| {
                                    let res = std::fs::write(&trial_path, trial).map_err(anyhow::Error::from).and_then(|_| run_lean(&trial_path));
                                    res.unwrap_or_else(|e| {
                                        failed.get_or_insert(e);
                                        String::new()
                                    })
                                },
                                &mut |line| eprintln!("draft: {line}"),
                            );
                            let _ = std::fs::remove_file(&trial_path);
                            let _ = std::fs::remove_file(trial_path.with_extension("out"));
                            if let Some(e) = failed {
                                return Err(e.context("checking a draft with Lean"));
                            }
                            eprintln!("Claude ({}): {tokens_in} input and {tokens_out} output tokens", daml_lf_audit::draft::MODEL);
                            // Each accepted draft is kept in the file Lean checked it in.
                            for (name, o) in &outcomes {
                                if let daml_lf_audit::draft::Outcome::Claude { file, .. } = o {
                                    let p = lean_path.with_extension(format!("{name}.lean"));
                                    std::fs::write(&p, file)?;
                                    eprintln!("kept Claude's proof of {name} in {}", p.display());
                                }
                            }
                            Some(outcomes)
                        }
                        _ => None,
                    };
                    let mut open = 0;
                    for ((name, auto_proved), t) in auto.into_iter().zip(&r.theorems) {
                        let o = outcomes.as_ref().and_then(|o| o.iter().find(|(n, _)| n == &name)).map(|(_, o)| o);
                        let how = match o {
                            Some(daml_lf_audit::draft::Outcome::Claude { round, attempts, .. }) => {
                                Some(format!(" (proved by Claude's draft, round {round}, attempt {attempts})"))
                            }
                            _ if auto_proved => None,
                            Some(daml_lf_audit::draft::Outcome::Open { attempts, .. }) if *attempts > 0 => {
                                Some(format!(" ({attempts} drafts by Claude, none accepted)"))
                            }
                            _ => None,
                        };
                        let proved = auto_proved || matches!(o, Some(daml_lf_audit::draft::Outcome::Claude { .. }));
                        if !proved {
                            open += 1;
                        }
                        println!("{:<10} {:<48} {}{}", if proved { "proved" } else { "open" }, name, t.claim, how.unwrap_or_default());
                    }
                    eprintln!(
                        "{} of {} proved; Lean's output is in {}",
                        r.theorems.len() - open,
                        r.theorems.len(),
                        lean_path.with_extension("out").display()
                    );
                }
            }
        }
    }
    Ok(())
}
