use anyhow::{bail, Context, Result};
use archive::LoadedPackage;
use clap::{Parser, Subcommand};
use daml_lf_audit::{archive, audit, dar, diagram, pretty, quint};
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
        /// value and both return values of one shape (for comparing models:
        /// for every choice both translate, both should allow the same
        /// transactions, up to the ids of new contracts).
        #[arg(long)]
        no_merge: bool,
        /// Further DARs whose templates may implement the main package's
        /// interfaces (or interfaces it uses). Their templates join the
        /// model only as implementers and as templates those choices use.
        #[arg(long = "with", value_name = "DAR", value_delimiter = ',')]
        with: Vec<PathBuf>,
        /// Write the module here instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// Print a JSON coverage report (what was translated, what was dropped and why)
        /// instead of the module.
        #[arg(long)]
        report: bool,
    },
    /// Draw the main package's contract lifecycle as a Mermaid flowchart
    /// (Markdown), coloured by what `quint` with the same options models.
    Diagram {
        file: PathBuf,
        #[arg(long, value_delimiter = ',', default_value = "alice,bob,bank")]
        parties: Vec<String>,
        #[arg(
            long,
            value_delimiter = ',',
            allow_hyphen_values = true,
            default_value = "0,10,100"
        )]
        amounts: Vec<String>,
        /// As for `quint`.
        #[arg(long)]
        multi_party: bool,
        /// As for `quint`: colour the choices by the `--any-value` model.
        #[arg(long)]
        any_value: bool,
        /// As for `quint`.
        #[arg(long)]
        no_merge: bool,
        /// As for `quint`.
        #[arg(long = "with", value_name = "DAR", value_delimiter = ',')]
        with: Vec<PathBuf>,
        /// Write the Markdown here instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
    /// Draw an ITF trace of a model `quint` generated (`quint run
    /// --out-itf`) as a Mermaid sequence diagram (Markdown).
    Trace {
        itf: PathBuf,
        /// The DAR the model came from (with the same `--with` DARs), to
        /// show Numeric fields as decimals.
        #[arg(long)]
        dar: Option<PathBuf>,
        #[arg(long = "with", value_name = "DAR", value_delimiter = ',')]
        with: Vec<PathBuf>,
        /// The property the trace's last state violates, to mark it.
        #[arg(long)]
        violation: Option<String>,
        /// A heading for the document.
        #[arg(long)]
        title: Option<String>,
        /// Write the Markdown here instead of stdout.
        #[arg(short, long)]
        out: Option<PathBuf>,
    },
}

/// Loads `file` and the `--with` DARs, generates the Quint model on a
/// thread with a big stack (the evaluator recurses through daml-stdlib),
/// and hands the world, the main package and the model to `f`.
fn with_model<T: Send + 'static>(
    file: &Path,
    with: &[PathBuf],
    mut opts: quint::Options,
    f: impl for<'a> FnOnce(&audit::World<'a>, &'a LoadedPackage, Result<quint::Output, String>) -> T
        + Send
        + 'static,
) -> Result<T> {
    let mut l = load(file)?;
    for w in with {
        let extra = load(w)?;
        for p in extra.pkgs {
            if !l.pkgs.iter().any(|q| q.id == p.id) {
                l.pkgs.push(p);
            }
        }
        opts.with.push(
            w.file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
    }
    opts.source = file
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            let world = audit::World::new(&l.pkgs, &l.main_id);
            let main = l
                .pkgs
                .iter()
                .find(|p| p.id == l.main_id)
                .expect("main package");
            let o = quint::generate(&world, main, &opts);
            f(&world, main, o)
        })?
        .join()
        .map_err(|_| anyhow::anyhow!("quint generator panicked"))
}

fn write_or_print(out: &Option<PathBuf>, text: &str) -> Result<()> {
    match out {
        Some(path) => {
            std::fs::write(path, text)?;
            eprintln!("wrote {}", path.display());
        }
        None => print!("{text}"),
    }
    Ok(())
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
            with,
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
                        },
                    )
                    .map(|o| {
                        let rep = serde_json::json!({
                            "package": main.name(),
                            "version": main.version(),
                            "package_id": main.id,
                            "any_value": any_value,
                            "merge_paths": !no_merge,
                            "with": with_names,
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
        Cmd::Diagram {
            file,
            parties,
            amounts,
            multi_party,
            any_value,
            no_merge,
            with,
            out,
        } => {
            let opts = quint::Options {
                parties,
                amounts,
                source: String::new(),
                multi_party,
                any_value,
                merge_paths: !no_merge,
                with: vec![],
            };
            let text = with_model(&file, &with, opts, |w, main, o| {
                o.map(|o| diagram::lifecycle(w, main, &o))
            })?
            .map_err(|e| anyhow::anyhow!(e))?;
            write_or_print(&out, &text)?;
        }
        Cmd::Trace {
            itf,
            dar,
            with,
            violation,
            title,
            out,
        } => {
            let trace: serde_json::Value = serde_json::from_slice(
                &std::fs::read(&itf).with_context(|| format!("reading {}", itf.display()))?,
            )
            .with_context(|| format!("{} is not JSON", itf.display()))?;
            let templates = match &dar {
                None => Default::default(),
                Some(d) => {
                    let opts = quint::Options {
                        parties: vec!["alice".into()],
                        amounts: vec!["0".into()],
                        source: String::new(),
                        multi_party: false,
                        any_value: false,
                        merge_paths: true,
                        with: vec![],
                    };
                    with_model(d, &with, opts, |_, _, o| {
                        o.map(|o| {
                            o.templates
                                .iter()
                                .map(|t| (t.name.clone(), diagram::TemplateInfo::from(t)))
                                .collect::<std::collections::BTreeMap<_, _>>()
                        })
                    })?
                    .map_err(|e| anyhow::anyhow!(e))?
                }
            };
            let text = diagram::trace(
                &trace,
                &diagram::TraceOptions {
                    templates,
                    violation,
                    title,
                },
            )
            .map_err(|e| anyhow::anyhow!(e))?;
            write_or_print(&out, &text)?;
        }
    }
    Ok(())
}
