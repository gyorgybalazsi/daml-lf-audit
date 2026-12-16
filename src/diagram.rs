//! Mermaid diagrams of a Daml model (issue #41).
//!
//! * [`lifecycle`]: a flowchart of the main package's templates, interfaces
//!   and choices, with what each choice does on the ledger and whether
//!   `lfaudit quint` put it in the model.
//! * [`trace`]: a sequence diagram of one Quint run, read from an ITF trace
//!   (Quint's JSON trace format) of a model `lfaudit quint` generated.
//!
//! Both return Markdown with a fenced `mermaid` block, which GitHub, mdBook
//! (with its Mermaid plugin) and Obsidian render as a diagram.

use crate::archive::LoadedPackage;
use crate::audit::{Effect, World};
use crate::proto::daml_lf_2 as lf;
use crate::quint::{self, ident};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

type Key = (String, String, String);

/// What `lfaudit quint` did with one action of the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Translated, with the number of paths.
    In { paths: usize, bounded: bool },
    /// Translated with `--any-value` standing in for values it could not
    /// compute (the reasons).
    Approx { paths: usize, why: Vec<String> },
    /// Left out of the model, with the reason.
    Out(String),
}

impl Status {
    /// The Mermaid class: a worse status has a higher rank.
    fn rank(&self) -> u8 {
        match self {
            Status::In { .. } => 0,
            Status::Approx { .. } => 1,
            Status::Out(_) => 2,
        }
    }
    fn class(&self) -> &'static str {
        ["modelled", "approx", "dropped"][self.rank() as usize]
    }
    fn describe(&self) -> String {
        match self {
            Status::In { paths, bounded } => format!(
                "in the model ({paths} path{}{})",
                if *paths == 1 { "" } else { "s" },
                if *bounded { ", long lists cut off" } else { "" }
            ),
            Status::Approx { paths, why } => format!(
                "in the model with unknown values ({paths} path{}): {}",
                if *paths == 1 { "" } else { "s" },
                why.join("; ")
            ),
            Status::Out(why) => format!("**left out**: {why}"),
        }
    }
}

/// Whether `label` is the action `lfaudit quint` writes for choice `c` of
/// interface `i` on template `t`: `T.I.C`, where `I` is qualified by its
/// module's last name (`HoldingV1_Holding`) when two interfaces that `T`
/// implements share a name.
fn is_iface_action(label: &str, t: &str, i: &str, c: &str) -> bool {
    let parts: Vec<&str> = label.split('.').collect();
    parts.len() == 3
        && parts[0] == t
        && parts[2] == c
        && (parts[1] == i || parts[1].ends_with(&format!("_{i}")))
}

/// An interface choice is one action per implementer; its box shows the
/// worst of them, so a choice left out for one implementer is never drawn
/// as modelled.
fn worst<'s>(statuses: impl Iterator<Item = &'s Status>) -> Option<Status> {
    statuses.max_by_key(|s| s.rank()).cloned()
}

/// The status of the action `label` (`create T`, `T.C` or `T.I.C`), or
/// `None` when the generator never considered it.
pub fn status(out: &quint::Output, label: &str) -> Option<Status> {
    if let Some((_, paths)) = out.translated.iter().find(|(a, _)| a == label) {
        if let Some((_, why)) = out.approximated.iter().find(|(a, _)| a == label) {
            return Some(Status::Approx {
                paths: *paths,
                why: why.clone(),
            });
        }
        return Some(Status::In {
            paths: *paths,
            bounded: out.bounded.iter().any(|a| a == label),
        });
    }
    out.skipped
        .iter()
        .find(|(a, _)| a == label)
        .map(|(_, why)| Status::Out(why.clone()))
}

/// A short reading of a party expression: the payload fields (`owner`),
/// choice argument fields (`arg.newOwner`), interface view fields
/// (`view.holder`) and interface methods (`getOwner(this)`) it reads, in
/// order, and whether that is all it does. `complete` is false as soon as
/// any other token appears: a literal, a field of another value, a call,
/// `++`, a `case`. Then the label says `computed` too, so a diagram never
/// shows fewer parties than the code can name.
pub struct Parties {
    pub names: Vec<String>,
    pub complete: bool,
    /// The expression is an empty list (damlc's `\this. nil` for a template
    /// without observers).
    pub empty: bool,
}

/// Tokens that party expressions are built from without computing
/// anything: binders, `let`, and the Daml-LF helpers that turn a party or
/// a list of parties into a list.
fn plumbing(t: &str) -> bool {
    let name = t.trim_start_matches('\\').trim_end_matches('.');
    let is_var = |n: &str| {
        n == "this" || n == "arg" || (n.starts_with("ds") && n[2..].chars().all(|c| c.is_ascii_digit()))
    };
    if is_var(name) || matches!(t, "let" | "in" | "=" | "unit" | "nil" | "cons" | "@Party") {
        return true;
    }
    let Some((_, f)) = t.rsplit_once(':') else {
        return false;
    };
    matches!(f, "toParties" | "view" | "concat")
        || f.starts_with("$ctoParties")
        || f.starts_with("$fIsParties")
        || f.starts_with("$fHasInterfaceView")
}

pub fn parties(text: &str) -> Parties {
    let toks: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c == '(' || c == ')')
        .filter(|t| !t.is_empty())
        .collect();
    let mut out: Vec<String> = Vec::new();
    let mut complete = true;
    let mut used = vec![false; toks.len()];
    for (i, t) in toks.iter().enumerate() {
        let next = toks.get(i + 1).copied().unwrap_or("");
        let mut name = None;
        // An interface method applied to the contract: `Module:method this`.
        if let Some((_, m)) = t.rsplit_once(':') {
            if next == "this" && !m.contains('.') && m.starts_with(|c: char| c.is_ascii_lowercase()) {
                name = Some(format!("{m}(this)"));
            }
        }
        // A field projection prints as `Module:Type.field`.
        if name.is_none() {
            if let Some((ty, field)) = t.rsplit_once('.') {
                if ty.contains(':') && field.starts_with(|c: char| c.is_ascii_lowercase()) {
                    name = if next == "arg" {
                        Some(format!("arg.{field}"))
                    } else if ty.ends_with("View") && next.ends_with(":view") {
                        Some(format!("view.{field}"))
                    } else if next == "this" || next == "ds" || (next.starts_with("ds") && next[2..].chars().all(|c| c.is_ascii_digit())) {
                        Some(field.to_string())
                    } else {
                        None
                    };
                }
            }
        }
        if let Some(n) = name {
            used[i] = true;
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    for (i, t) in toks.iter().enumerate() {
        if !used[i] && !plumbing(t) {
            complete = false;
        }
    }
    let empty = complete && out.is_empty() && toks.contains(&"nil") && !toks.contains(&"cons");
    Parties { names: out, complete, empty }
}

/// The label of a party expression: its names, plus `computed` unless they
/// are all it reads.
fn label_of(ps: &Parties) -> String {
    match (ps.names.is_empty(), ps.complete) {
        (true, _) => "computed".into(),
        (false, true) => ps.names.join(", "),
        (false, false) => format!("{}, computed", ps.names.join(", ")),
    }
}

fn party_label(w: &World, p: &LoadedPackage, e: Option<&lf::Expr>) -> String {
    match e {
        None => "?".into(),
        Some(e) => label_of(&parties(&w.expr_text(p, e))),
    }
}

/// Text for a Mermaid label inside `"..."`.
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "#quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Text for a Markdown table cell.
fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

struct Node {
    decl: String,
}

/// The lifecycle flowchart of the main package, coloured by what `out`
/// (the `lfaudit quint` run with the same options) modelled.
pub fn lifecycle(w: &World, main: &LoadedPackage, out: &quint::Output) -> String {
    // Quint name of each modelled template.
    let qname: BTreeMap<&Key, &str> = out
        .templates
        .iter()
        .map(|t| (&t.key, t.name.as_str()))
        .collect();
    let display = |k: &Key| -> String {
        if k.0 == main.id {
            format!("{}:{}", k.1, k.2)
        } else {
            let pname = w
                .package(&k.0)
                .map(|p| p.name())
                .unwrap_or_else(|| k.0[..8.min(k.0.len())].to_string());
            format!("{pname}:{}:{}", k.1, k.2)
        }
    };

    let mut nodes_by_module: BTreeMap<String, Vec<Node>> = BTreeMap::new();
    let mut ids: BTreeMap<String, String> = BTreeMap::new(); // display name -> node id
    let mut edges: Vec<String> = Vec::new();
    let mut rows: Vec<(Option<String>, [String; 4])> = Vec::new();
    let mut next = 0usize;
    let mut fresh = |prefix: &str| {
        next += 1;
        format!("{prefix}{next}")
    };

    // (node id, choice body, package) of each choice, for the effect edges.
    let mut bodies: Vec<(String, &LoadedPackage, &lf::Expr)> = Vec::new();
    // Choice node ids by (template display name, choice).
    let mut choice_ids: BTreeMap<(String, String), String> = BTreeMap::new();

    for m in &main.pkg.modules {
        let module = main.dname(m.name_interned_dname);
        for tp in &m.templates {
            let name = main.dname(tp.tycon_interned_dname);
            let key: Key = (main.id.clone(), module.clone(), name.clone());
            let disp = display(&key);
            let tid = fresh("T");
            ids.insert(disp.clone(), tid.clone());
            let st = match qname.get(&key) {
                Some(q) => status(out, &format!("create {q}")),
                None => status(out, &format!("create {}", ident(&name))),
            }
            .unwrap_or_else(|| Status::Out("template not in the model".into()));
            let sig = party_label(w, main, tp.signatories.as_ref());
            // Observers: named when they are fields; left out when there
            // are none (damlc writes an empty list).
            let obs = match tp.observers.as_ref() {
                None => String::new(),
                Some(e) => {
                    let ps = parties(&w.expr_text(main, e));
                    if ps.empty {
                        String::new()
                    } else {
                        format!("<br/>observer: {}", esc(&label_of(&ps)))
                    }
                }
            };
            nodes_by_module.entry(module.clone()).or_default().push(Node {
                decl: format!(
                    "{tid}[\"<b>{}</b><br/>signatory: {}{obs}\"]:::{}",
                    esc(&name),
                    esc(&sig),
                    st.class()
                ),
            });
            rows.push((
                None,
                [format!("`{}`", cell(&name)), "create".into(), format!("signatory: {}", cell(&sig)), cell(&st.describe())],
            ));
            for ch in &tp.choices {
                let cname = main.id(ch.name_interned_str);
                if cname == "Archive" {
                    continue;
                }
                let cid = fresh("C");
                choice_ids.insert((disp.clone(), cname.clone()), cid.clone());
                let label = match qname.get(&key) {
                    Some(q) => format!("{q}.{cname}"),
                    None => format!("{}.{cname}", ident(&name)),
                };
                let st = status(out, &label)
                    .unwrap_or_else(|| Status::Out("template not in the model".into()));
                let ctl = party_label(w, main, ch.controllers.as_ref());
                nodes_by_module.entry(module.clone()).or_default().push(Node {
                    decl: format!(
                        "{cid}([\"{}<br/>controller: {}\"]):::{}",
                        esc(&cname),
                        esc(&ctl),
                        st.class()
                    ),
                });
                edges.push(if ch.consuming {
                    format!("{cid} ==>|consumes| {tid}")
                } else {
                    format!("{cid} -.->|non-consuming| {tid}")
                });
                if let Some(u) = ch.update.as_ref() {
                    bodies.push((cid.clone(), main, u));
                }
                rows.push((
                    Some(cid.clone()),
                    [
                        format!("`{}`", cell(&name)),
                        format!("`{}` ({})", cell(&cname), if ch.consuming { "consuming" } else { "non-consuming" }),
                        format!("controller: {}", cell(&ctl)),
                        cell(&st.describe()),
                    ],
                ));
            }
        }
    }

    // Interfaces: the main package's, then those of other packages that its
    // templates implement (their choices run on the main package's
    // contracts too).
    let mut ifaces: Vec<(Key, &LoadedPackage, &lf::DefInterface)> = Vec::new();
    for m in &main.pkg.modules {
        let module = main.dname(m.name_interned_dname);
        for itf in &m.interfaces {
            let key: Key = (main.id.clone(), module.clone(), main.dname(itf.tycon_interned_dname));
            ifaces.push((key, main, itf));
        }
    }
    for m in &main.pkg.modules {
        for tp in &m.templates {
            for imp in &tp.implements {
                let ik = main.tycon(imp.interface.as_ref()).absolute(&main.id);
                if ifaces.iter().any(|(k, _, _)| *k == ik) {
                    continue;
                }
                if let Some((ip, idef)) = w.interface_by_key(&ik) {
                    ifaces.push((ik, ip, idef));
                }
            }
        }
    }
    {
        for (key, ip, itf) in &ifaces {
            let (ip, itf) = (*ip, *itf);
            let name = key.2.clone();
            let disp = display(key);
            let local = key.0 == main.id;
            let group = if local {
                key.1.clone()
            } else {
                disp.rsplit_once(':').map(|(g, _)| g.to_string()).unwrap_or_default()
            };
            let iid = fresh("I");
            ids.insert(disp.clone(), iid.clone());
            nodes_by_module.entry(group.clone()).or_default().push(Node {
                decl: format!(
                    "{iid}{{{{\"<b>{}</b><br/>interface\"}}}}:::{}",
                    esc(&name),
                    if local { "iface" } else { "external" }
                ),
            });
            // Its implementers in the model.
            let implementers: Vec<&quint::ModelTemplate> = out
                .templates
                .iter()
                .filter(|t| {
                    w.template_by_key(&t.key).is_some_and(|(tp_p, tp)| {
                        tp.implements
                            .iter()
                            .any(|x| tp_p.tycon(x.interface.as_ref()).absolute(&tp_p.id) == *key)
                    })
                })
                .collect();
            for ch in &itf.choices {
                let cname = ip.id(ch.name_interned_str);
                if cname == "Archive" {
                    continue;
                }
                let cid = fresh("C");
                choice_ids.insert((disp.clone(), cname.clone()), cid.clone());
                // One action per implementer: `T.I.C`, where I may be
                // qualified by its module when two interfaces share a name.
                let short = ident(&name);
                let per: Vec<(String, Status)> = implementers
                    .iter()
                    .map(|t| {
                        let found = out
                            .translated
                            .iter()
                            .map(|(a, _)| a)
                            .chain(out.skipped.iter().map(|(a, _)| a))
                            .find(|a| is_iface_action(a, &t.name, &short, &cname));
                        let st = found
                            .and_then(|a| status(out, a))
                            .unwrap_or_else(|| Status::Out("not generated".into()));
                        (t.name.clone(), st)
                    })
                    .collect();
                // Without implementers the generator reports `I.C` itself.
                let st = worst(per.iter().map(|(_, s)| s))
                    .or_else(|| status(out, &format!("{short}.{cname}")))
                    .unwrap_or_else(|| Status::Out("no template in the model implements this interface".into()));
                let ctl = party_label(w, ip, ch.controllers.as_ref());
                nodes_by_module.entry(group.clone()).or_default().push(Node {
                    decl: format!(
                        "{cid}([\"{}<br/>controller: {}\"]):::{}",
                        esc(&cname),
                        esc(&ctl),
                        st.class()
                    ),
                });
                edges.push(if ch.consuming {
                    format!("{cid} ==>|consumes| {iid}")
                } else {
                    format!("{cid} -.->|non-consuming| {iid}")
                });
                if let Some(u) = ch.update.as_ref() {
                    bodies.push((cid.clone(), ip, u));
                }
                let desc = if per.is_empty() {
                    st.describe()
                } else {
                    per.iter()
                        .map(|(t, s)| format!("{t}: {}", s.describe()))
                        .collect::<Vec<_>>()
                        .join("<br/>")
                };
                rows.push((
                    Some(cid.clone()),
                    [
                        format!("`{}` (interface{})", cell(&name), if local { "" } else { ", other package" }),
                        format!("`{}` ({})", cell(&cname), if ch.consuming { "consuming" } else { "non-consuming" }),
                        format!("controller: {}", cell(&ctl)),
                        cell(&desc),
                    ],
                ));
            }
        }
    }

    // `implements` edges.
    for m in &main.pkg.modules {
        let module = main.dname(m.name_interned_dname);
        for tp in &m.templates {
            let tdisp = display(&(main.id.clone(), module.clone(), main.dname(tp.tycon_interned_dname)));
            for imp in &tp.implements {
                let ik = main.tycon(imp.interface.as_ref()).absolute(&main.id);
                let idisp = display(&ik);
                let target = external(&idisp, &mut ids, &mut nodes_by_module, &mut fresh, true);
                edges.push(format!("{} -. implements .-> {target}", ids[&tdisp]));
            }
        }
    }

    // Implementers from other packages (`--with`) that the model holds:
    // they decide the colour of the interface choices, so they are drawn.
    for t in out.templates.iter().filter(|t| t.key.0 != main.id) {
        let Some((tp_p, tp)) = w.template_by_key(&t.key) else {
            continue;
        };
        for imp in &tp.implements {
            let ik = tp_p.tycon(imp.interface.as_ref()).absolute(&tp_p.id);
            if !ifaces.iter().any(|(k, _, _)| *k == ik) {
                continue;
            }
            let target = ids[&display(&ik)].clone();
            let tid = external(&display(&t.key), &mut ids, &mut nodes_by_module, &mut fresh, false);
            edges.push(format!("{tid} -. implements .-> {target}"));
        }
    }

    // What each choice does.
    let mut effect_cells: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (cid, bp, body) in &bodies {
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for eff in w.effects(bp, body).keys() {
            let (target, label, dotted) = match eff {
                Effect::Create(t) => (node_for(t, &mut ids, &mut nodes_by_module, &mut fresh, false), "creates".to_string(), false),
                Effect::CreateInterface(t) => (node_for(t, &mut ids, &mut nodes_by_module, &mut fresh, true), "creates".to_string(), false),
                Effect::Exercise(t, c) | Effect::ExerciseInterface(t, c) | Effect::ExerciseByKey(t, c) => {
                    let iface = matches!(eff, Effect::ExerciseInterface(..));
                    if c == "Archive" {
                        (node_for(t, &mut ids, &mut nodes_by_module, &mut fresh, iface), "archives".to_string(), false)
                    } else if let Some(id) = choice_ids.get(&(t.clone(), c.clone())) {
                        (id.clone(), "exercises".to_string(), false)
                    } else {
                        (node_for(t, &mut ids, &mut nodes_by_module, &mut fresh, iface), format!("exercises {c}"), false)
                    }
                }
                Effect::Fetch(t) | Effect::FetchByKey(t) => {
                    (node_for(t, &mut ids, &mut nodes_by_module, &mut fresh, false), "fetches".to_string(), true)
                }
                // A lookup by key also succeeds when no contract has the key.
                Effect::LookupByKey(t) => {
                    (node_for(t, &mut ids, &mut nodes_by_module, &mut fresh, false), "looks up".to_string(), true)
                }
                Effect::FetchInterface(t) => (node_for(t, &mut ids, &mut nodes_by_module, &mut fresh, true), "fetches".to_string(), true),
                Effect::GetTime | Effect::Builtin(_) => continue,
            };
            effect_cells.entry(cid.clone()).or_default().push(eff.to_string());
            if seen.insert(format!("{target}{label}")) {
                edges.push(if dotted {
                    format!("{cid} -.->|{label}| {target}")
                } else {
                    format!("{cid} -->|{label}| {target}")
                });
            }
        }
    }

    let mut s = String::new();
    let _ = writeln!(
        s,
        "# Contract lifecycle: {} {}\n\nGenerated by `lfaudit diagram` from package `{}` ({}). Regenerate instead of editing.\n",
        main.name(),
        main.version(),
        main.name(),
        &main.id[..12.min(main.id.len())]
    );
    let _ = writeln!(s, "```mermaid\nflowchart LR");
    for line in [
        "classDef modelled fill:#e6f4ea,stroke:#1e7b34,color:#000",
        "classDef approx fill:#fff4ce,stroke:#a67c00,color:#000",
        "classDef dropped fill:#fde7e9,stroke:#b3261e,stroke-dasharray:5 3,color:#000",
        "classDef iface fill:#eef2ff,stroke:#3b4cca,color:#000",
        "classDef external fill:#f4f4f4,stroke:#888,stroke-dasharray:2 2,color:#000",
    ] {
        let _ = writeln!(s, "  {line}");
    }
    for (module, nodes) in &nodes_by_module {
        let sid = format!("M_{}", ident(module));
        let _ = writeln!(s, "  subgraph {sid}[\"{}\"]", esc(module));
        for n in nodes {
            let _ = writeln!(s, "    {}", n.decl);
        }
        let _ = writeln!(s, "  end");
    }
    for e in &edges {
        let _ = writeln!(s, "  {e}");
    }
    let _ = writeln!(s, "```\n");
    let _ = writeln!(
        s,
        "Rectangles are templates (with their signatories), hexagons interfaces, rounded boxes choices \
         (with their controllers). Every arrow starts at a choice. A thick `consumes` arrow points to the template whose contract \
         the choice consumes, a dotted `non-consuming` one to the template whose contract it leaves active. \
         The other arrows show what the choice creates, exercises, archives or fetches, directly or through \
         any function it calls. Green: in the Quint model. Yellow: in the model, with \
         unknown values standing in for what `lfaudit quint` could not compute (`--any-value`). Red, dashed: \
         left out of the model, so the model checker never runs it. Grey: defined in another package. Every \
         template's `Archive` choice is left out of the drawing.\n"
    );
    let _ = writeln!(s, "| Template | Action | Parties | Does | In the Quint model |");
    let _ = writeln!(s, "|---|---|---|---|---|");
    for (cid, [t, a, p, st]) in rows {
        let does = cid
            .and_then(|c| effect_cells.get(&c))
            .map(|v| v.iter().map(|e| cell(e)).collect::<Vec<_>>().join("<br/>"))
            .unwrap_or_default();
        let _ = writeln!(s, "| {t} | {a} | {p} | {does} | {st} |");
    }
    s
}

fn node_for(
    disp: &str,
    ids: &mut BTreeMap<String, String>,
    nodes: &mut BTreeMap<String, Vec<Node>>,
    fresh: &mut impl FnMut(&str) -> String,
    iface: bool,
) -> String {
    external(disp, ids, nodes, fresh, iface)
}

/// The node of a template or interface, declaring it as external (in its
/// package's subgraph) if the main package does not define it.
fn external(
    disp: &str,
    ids: &mut BTreeMap<String, String>,
    nodes: &mut BTreeMap<String, Vec<Node>>,
    fresh: &mut impl FnMut(&str) -> String,
    iface: bool,
) -> String {
    if let Some(id) = ids.get(disp) {
        return id.clone();
    }
    let id = fresh("X");
    let (group, name) = disp.rsplit_once(':').unwrap_or(("", disp));
    let decl = if iface {
        format!("{id}{{{{\"<b>{}</b><br/>interface\"}}}}:::external", esc(name))
    } else {
        format!("{id}[\"<b>{}</b>\"]:::external", esc(name))
    };
    nodes.entry(group.to_string()).or_default().push(Node { decl });
    ids.insert(disp.to_string(), id.clone());
    id
}

/// A template's payload, for [`trace`].
#[derive(Clone, Default)]
pub struct TemplateInfo {
    /// Top-level fields in declaration order.
    pub fields: Vec<String>,
    /// Numeric fields as dotted paths (`amount`, `terms.price`), shown as
    /// decimals.
    pub numeric: Vec<String>,
}

impl From<&quint::ModelTemplate> for TemplateInfo {
    fn from(t: &quint::ModelTemplate) -> Self {
        TemplateInfo {
            fields: t.fields.clone(),
            numeric: t.numeric.clone(),
        }
    }
}

/// A payload as text: its fields in `order` first, then the rest.
fn payload(v: &Value, info: &TemplateInfo) -> String {
    let Some(o) = v.as_object() else {
        return itf_value(v, "", &info.numeric);
    };
    let mut keys: Vec<&String> = info.fields.iter().filter(|f| o.contains_key(*f)).collect();
    keys.extend(o.keys().filter(|k| !info.fields.contains(k)));
    let fields: Vec<String> = keys
        .iter()
        .map(|k| format!("{k}: {}", itf_value(&o[*k], k, &info.numeric)))
        .collect();
    format!("{{{}}}", fields.join(", "))
}

/// Options for [`trace`].
#[derive(Default)]
pub struct TraceOptions {
    /// What the DAR says about each template, by Quint name. Without it,
    /// Numeric values show as the model's fixed-point ints and payload
    /// fields in alphabetical order.
    pub templates: BTreeMap<String, TemplateInfo>,
    /// The property the last state violates, to mark it.
    pub violation: Option<String>,
    /// A heading for the document.
    pub title: Option<String>,
}

/// A value of an ITF trace, as text. `path` is the field path from the
/// payload root, to find Numeric fields.
fn itf_value(v: &Value, path: &str, numeric: &[String]) -> String {
    match v {
        Value::Object(o) => {
            if let Some(Value::String(n)) = o.get("#bigint") {
                return if numeric.iter().any(|p| p == path) {
                    decimal(n)
                } else {
                    n.clone()
                };
            }
            if let Some(Value::Array(xs)) = o.get("#set") {
                let items: Vec<String> = xs.iter().map(|x| itf_value(x, "", &[])).collect();
                return format!("{{{}}}", items.join(", "));
            }
            if let Some(Value::Array(xs)) = o.get("#tup") {
                let items: Vec<String> = xs.iter().map(|x| itf_value(x, "", &[])).collect();
                return format!("({})", items.join(", "));
            }
            if let Some(Value::Array(kvs)) = o.get("#map") {
                let items: Vec<String> = kvs
                    .iter()
                    .filter_map(|kv| kv.as_array())
                    .filter(|kv| kv.len() == 2)
                    .map(|kv| format!("{} → {}", itf_value(&kv[0], "", &[]), itf_value(&kv[1], "", &[])))
                    .collect();
                return format!("[{}]", items.join(", "));
            }
            if let (Some(Value::String(tag)), Some(val)) = (o.get("tag"), o.get("value")) {
                if o.len() == 2 {
                    let inner = itf_value(val, "", &[]);
                    return if inner == "()" || inner == "{}" {
                        tag.clone()
                    } else {
                        format!("{tag}({inner})")
                    };
                }
            }
            let fields: Vec<String> = o
                .iter()
                .map(|(k, x)| {
                    let p = if path.is_empty() { k.clone() } else { format!("{path}.{k}") };
                    format!("{k}: {}", itf_value(x, &p, numeric))
                })
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
        Value::Array(xs) => format!(
            "[{}]",
            xs.iter().map(|x| itf_value(x, "", &[])).collect::<Vec<_>>().join(", ")
        ),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A fixed-point int of the model as a decimal (`1000000000000` -> `100`).
pub fn decimal(n: &str) -> String {
    let (neg, digits) = match n.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, n),
    };
    let k = quint::NUMERIC_DECIMALS as usize;
    let padded = format!("{digits:0>width$}", width = k + 1);
    let (int, frac) = padded.split_at(padded.len() - k);
    let frac = frac.trim_end_matches('0');
    let sign = if neg { "-" } else { "" };
    if frac.is_empty() {
        format!("{sign}{int}")
    } else {
        format!("{sign}{int}.{frac}")
    }
}

/// A contract of a trace: its id (numeric ids sort as numbers, so in the
/// order they were created) and its template.
type ContractKey = (Option<i128>, String, String);

/// The contracts of a state: (id, template) -> payload.
fn contracts(state: &serde_json::Map<String, Value>) -> BTreeMap<ContractKey, Value> {
    let mut out = BTreeMap::new();
    for (var, v) in state {
        let Some(t) = var.strip_suffix("_acs") else { continue };
        if var.starts_with("prev_") {
            continue;
        }
        if let Some(Value::Array(kvs)) = v.get("#map") {
            for kv in kvs.iter().filter_map(|kv| kv.as_array()) {
                if kv.len() == 2 {
                    let id = itf_value(&kv[0], "", &[]);
                    out.insert((id.parse().ok(), id, t.to_string()), kv[1].clone());
                }
            }
        }
    }
    out
}

/// Text for a Mermaid sequence diagram message or note: `#` and `;` have
/// meanings there, `<` and `>` would be read as HTML, and a line break
/// would end the statement.
fn seq_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '#' => out.push_str("#35;"),
            ';' => out.push_str("#59;"),
            '<' => out.push_str("#lt;"),
            '>' => out.push_str("#gt;"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// The sequence diagram of an ITF trace of a model `lfaudit quint` generated.
pub fn trace(itf: &Value, opts: &TraceOptions) -> Result<String, String> {
    let states = itf
        .get("states")
        .and_then(|s| s.as_array())
        .ok_or("not an ITF trace: no `states` list")?;
    if states.is_empty() {
        return Err("the ITF trace has no states".into());
    }
    let mut parties: Vec<String> = Vec::new();
    let mut steps: Vec<(Vec<String>, String, Vec<String>, Vec<String>)> = Vec::new();
    let mut before: Option<BTreeMap<ContractKey, Value>> = None;
    let show = |(_, id, t): &ContractKey, p: &Value| {
        let info = opts.templates.get(t).cloned().unwrap_or_default();
        format!("{t} #{id} {}", payload(p, &info))
    };
    let mut initial: Vec<String> = Vec::new();
    for (i, st) in states.iter().enumerate() {
        let st = st.as_object().ok_or("an ITF state is not an object")?;
        let now = contracts(st);
        match &before {
            None => {
                initial = now.iter().map(|(k, p)| show(k, p)).collect();
            }
            Some(prev) => {
                let actors: Vec<String> = match st.get("lastActors").and_then(|a| a.get("#set")) {
                    Some(Value::Array(xs)) => xs.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
                    _ => st
                        .get("lastActor")
                        .and_then(|a| a.as_str())
                        .map(|a| vec![a.to_string()])
                        .unwrap_or_default(),
                };
                let actors = if actors.is_empty() { vec!["?".to_string()] } else { actors };
                for a in &actors {
                    if !parties.contains(a) {
                        parties.push(a.clone());
                    }
                }
                let action = st
                    .get("lastAction")
                    .and_then(|a| a.as_str())
                    .unwrap_or("step")
                    .to_string();
                let archived: Vec<String> = prev
                    .iter()
                    .filter(|(k, p)| now.get(*k) != Some(*p))
                    .map(|(k, p)| show(k, p))
                    .collect();
                let created: Vec<String> = now
                    .iter()
                    .filter(|(k, p)| prev.get(*k) != Some(*p))
                    .map(|(k, p)| show(k, p))
                    .collect();
                steps.push((actors, action, created, archived));
            }
        }
        let _ = i;
        before = Some(now);
    }
    // Lifeline ids by position: two parties whose names differ only in
    // characters an id cannot hold must not share one.
    let pid = |p: &str| format!("P{}", parties.iter().position(|x| x == p).unwrap_or(0) + 1);
    let lines = |xs: &[String]| xs.iter().map(|x| seq_esc(x)).collect::<Vec<_>>().join("<br/>");
    let mut s = String::new();
    if let Some(t) = &opts.title {
        let _ = writeln!(s, "# {t}\n");
    }
    let _ = writeln!(
        s,
        "Generated by `lfaudit trace` from a Quint run of a model that `lfaudit quint` generated. \
         Each arrow is one transaction, from its submitter{} to the ledger, with the action. The note \
         under it lists the contracts it archived (`−`) and created (`+`), as `template #id payload`.\n",
        if states.iter().any(|s| s.get("lastActors").is_some()) {
            " (the first in alphabetical order, with the others named after the action)"
        } else {
            ""
        }
    );
    let _ = writeln!(s, "```mermaid\nsequenceDiagram");
    for p in &parties {
        let _ = writeln!(s, "  participant {} as {}", pid(p), seq_esc(p));
    }
    let _ = writeln!(s, "  participant L as Ledger");
    let span = parties.first().map(|p| format!("{},L", pid(p))).unwrap_or_else(|| "L".into());
    let _ = writeln!(
        s,
        "  Note over {span}: start: {}",
        if initial.is_empty() { "no contracts".to_string() } else { lines(&initial) }
    );
    // Quint writes only the initial state when that state already violates
    // the invariant.
    if steps.is_empty() {
        if let Some(v) = &opts.violation {
            let _ = writeln!(s, "  rect rgb(253, 231, 233)");
            let _ = writeln!(s, "  Note over {span}: ❌ {} is violated in the initial state", seq_esc(v));
            let _ = writeln!(s, "  end");
        }
    }
    let n = steps.len();
    for (i, (actors, action, created, archived)) in steps.iter().enumerate() {
        let last = i + 1 == n && opts.violation.is_some();
        if last {
            let _ = writeln!(s, "  rect rgb(253, 231, 233)");
        }
        let with = if actors.len() > 1 {
            format!(" (with {})", actors[1..].join(", "))
        } else {
            String::new()
        };
        let _ = writeln!(s, "  {}->>L: {}. {}{}", pid(&actors[0]), i + 1, seq_esc(action), seq_esc(&with));
        let mut note: Vec<String> = archived.iter().map(|c| format!("− {c}")).collect();
        note.extend(created.iter().map(|c| format!("+ {c}")));
        if note.is_empty() {
            note.push("no contract created or archived".into());
        }
        let _ = writeln!(s, "  Note over L: {}", lines(&note));
        if last {
            let _ = writeln!(
                s,
                "  Note over {span}: ❌ {} is violated in this state",
                seq_esc(opts.violation.as_deref().unwrap_or(""))
            );
            let _ = writeln!(s, "  end");
        }
    }
    let _ = writeln!(s, "```");
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn label(text: &str) -> String {
        label_of(&parties(text))
    }

    #[test]
    fn parties_reads_fields_arguments_views_and_methods() {
        assert_eq!(
            label(r"\this. let ds1 = Bank.Iou:Iou.owner this in \arg. DA.Internal.Template.Functions:$ctoParties ds1"),
            "owner"
        );
        assert_eq!(
            label(r"\this arg. let ds1 = Bank.Sloppy:SloppyIou.owner this in DA.Internal.Template.Functions:$ctoParties ds1"),
            "owner"
        );
        assert_eq!(label(r"\this arg. Bank.Sloppy:Redeem.actor arg"), "arg.actor");
        assert_eq!(
            label("(\\this arg. let ds1 = unit ds2 = unit in DA.Internal.Template.Functions:toParties DA.Internal.Template.Functions:$fIsPartiesParty (Bank.Asset:AssetView.holder (DA.Internal.Interface:view Bank.Asset:$fHasInterfaceViewAssetAssetView this))) this arg"),
            "view.holder"
        );
        assert_eq!(
            label("(\\this arg. let ds = unit ds1 = unit in DA.Internal.Template.Functions:toParties DA.Internal.Template.Functions:$fIsPartiesParty (Token:badgeHolder this)) this arg"),
            "badgeHolder(this)"
        );
        // Each field once, in order.
        assert_eq!(
            label(r"\this. cons (M:T.operator this) (cons (M:T.holder this) (cons (M:T.operator this) nil))"),
            "operator, holder"
        );
    }

    #[test]
    fn parties_says_computed_for_anything_else() {
        // Review finding: a field of another value, or a list built by a call,
        // must not vanish from the label.
        assert_eq!(label(r"\this. cons (M:T.owner other) nil"), "computed");
        assert_eq!(label(r"\this. M:T.owner this ++ M:mkList arg"), "owner, computed");
        assert_eq!(label("M:$csignatory this"), "computed");
        assert_eq!(label(r#"\this. cons "alice" nil"#), "computed");
    }

    #[test]
    fn only_an_empty_list_has_no_parties() {
        assert!(parties(r"\this. nil").empty);
        assert!(!parties(r"\this. cons (M:T.owner this) nil").empty);
        assert!(!parties(r"\this. cons (M:T.owner other) nil").empty);
        assert!(!parties(r"\this. case M:T.flag this of True -> M:T.owner this ; False -> nil").empty);
    }

    #[test]
    fn decimal_undoes_the_fixed_point() {
        assert_eq!(decimal("0"), "0");
        assert_eq!(decimal("1000000000000"), "100");
        assert_eq!(decimal("5000000000"), "0.5");
        assert_eq!(decimal("1"), "0.0000000001");
        assert_eq!(decimal("-25000000000"), "-2.5");
    }

    #[test]
    fn mermaid_text_is_escaped() {
        assert_eq!(seq_esc("#1; x"), "#35;1#59; x");
        assert_eq!(esc(r#"a "b" <c>"#), "a #quot;b#quot; &lt;c&gt;");
    }

    #[test]
    fn itf_values_print_as_quint_writes_them() {
        let v = json!({
            "n": {"#bigint": "20000000000"},
            "s": {"#set": ["a", "b"]},
            "t": {"#tup": [{"#bigint": "1"}, true]},
            "m": {"#map": [[{"#bigint": "1"}, "x"]]},
            "o": {"tag": "Some", "value": {"#bigint": "3"}},
            "e": {"tag": "None", "value": {"#tup": []}},
            "r": {"price": {"#bigint": "30000000000"}},
        });
        let num = vec!["n".to_string(), "r.price".to_string()];
        assert_eq!(
            itf_value(&v, "", &num),
            "{e: None, m: [1 → x], n: 2, o: Some(3), r: {price: 3}, s: {a, b}, t: (1, true)}"
        );
        // The same value without Numeric fields keeps the ints.
        assert!(itf_value(&v, "", &[]).contains("n: 20000000000"));
    }

    fn st(actors: Option<&[&str]>, action: &str, acs: Value) -> Value {
        let mut s = json!({ "lastAction": action, "T_acs": acs, "prev_T_acs": {"#map": []} });
        match actors {
            Some(a) => s["lastActors"] = json!({ "#set": a }),
            None => s["lastActor"] = json!("alice"),
        }
        s
    }

    #[test]
    fn a_changed_payload_is_an_archive_and_a_create() {
        let c = |amount: &str| json!({"#map": [[{"#bigint": "7"}, {"amount": {"#bigint": amount}, "owner": "bob"}]]});
        let itf = json!({"states": [
            st(None, "init", json!({"#map": []})),
            st(Some(&["alice", "bob"]), "create T", c("1")),
            st(Some(&["bob"]), "T.Bump", c("2")),
        ]});
        let mut templates = BTreeMap::new();
        templates.insert(
            "T".to_string(),
            TemplateInfo { fields: vec!["owner".into(), "amount".into()], numeric: vec![] },
        );
        let md = trace(&itf, &TraceOptions { templates, violation: None, title: None }).unwrap();
        assert!(md.contains("P1->>L: 1. create T (with bob)"), "{md}");
        assert!(md.contains("P2->>L: 2. T.Bump\n"), "{md}");
        assert!(
            md.contains("Note over L: − T #35;7 {owner: bob, amount: 1}<br/>+ T #35;7 {owner: bob, amount: 2}"),
            "{md}"
        );
        // `prev_` maps are the model's bookkeeping, not contracts.
        assert!(!md.contains("prev_"), "{md}");
        assert!(!md.contains("rect"), "{md}");
    }

    #[test]
    fn contracts_sort_by_id_as_numbers() {
        let acs = json!({"#map": [
            [{"#bigint": "10"}, {"a": "x"}],
            [{"#bigint": "2"}, {"a": "y"}],
        ]});
        let st = json!({ "B_acs": acs, "A_acs": {"#map": [[{"#bigint": "5"}, {"a": "z"}]]} });
        let ids: Vec<String> = contracts(st.as_object().unwrap()).keys().map(|k| k.1.clone()).collect();
        assert_eq!(ids, ["2", "5", "10"]);
    }

    #[test]
    fn interface_actions_match_qualified_names() {
        assert!(is_iface_action("Coin.Token.Transfer", "Coin", "Token", "Transfer"));
        assert!(is_iface_action("Coin.HoldingV1_Holding.Lock", "Coin", "Holding", "Lock"));
        assert!(!is_iface_action("Coin.Token.Transfer", "Coin2", "Token", "Transfer"));
        assert!(!is_iface_action("Coin.Token.Transfer", "Coin", "Badge", "Transfer"));
        assert!(!is_iface_action("Coin.Transfer", "Coin", "Token", "Transfer"));
    }

    #[test]
    fn an_interface_choice_shows_its_worst_implementer() {
        let ok = Status::In { paths: 1, bounded: false };
        let approx = Status::Approx { paths: 1, why: vec!["x".into()] };
        let out = Status::Out("y".into());
        assert_eq!(worst([&ok, &out, &approx].into_iter()), Some(out.clone()));
        assert_eq!(worst([&approx, &ok].into_iter()), Some(approx));
        assert_eq!(worst([].into_iter()), None);
    }

    #[test]
    fn a_trace_needs_states() {
        assert!(trace(&json!({"vars": []}), &TraceOptions::default()).is_err());
        assert!(trace(&json!({"states": []}), &TraceOptions::default()).is_err());
    }

    #[test]
    fn a_violation_in_the_initial_state_is_marked() {
        let itf = json!({"states": [st(None, "init", json!({"#map": []}))]});
        let opts = TraceOptions { violation: Some("p".into()), ..Default::default() };
        let md = trace(&itf, &opts).unwrap();
        assert!(md.contains("Note over L: ❌ p is violated in the initial state"), "{md}");
        assert!(md.contains("rect"), "{md}");
        let md = trace(&itf, &TraceOptions::default()).unwrap();
        assert!(!md.contains("violated"), "{md}");
    }

    #[test]
    fn trace_text_cannot_break_the_diagram() {
        let acs = json!({"#map": [[{"#bigint": "1"}, {"note": "a\nb <b>x</b>; #1"}]]});
        let itf = json!({"states": [
            st(None, "init", json!({"#map": []})),
            st(Some(&["al-ice", "al_ice"]), "create T", acs),
        ]});
        let md = trace(&itf, &TraceOptions::default()).unwrap();
        assert!(
            md.contains("+ T #35;1 {note: a b #lt;b#gt;x#lt;/b#gt;#59; #35;1}"),
            "{md}"
        );
        // Every statement stays on one line: no raw newline inside a note.
        let body = md.split("```mermaid\n").nth(1).unwrap();
        assert!(body.lines().all(|l| l.starts_with("  ") || l == "sequenceDiagram" || l == "```"), "{md}");
        // Two parties whose names make the same identifier get two lifelines.
        assert!(md.contains("participant P1 as al-ice\n  participant P2 as al_ice"), "{md}");
    }
}
