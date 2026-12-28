//! `lfaudit plain-lean` (#138, stage 1 of #131): translate a DAR straight from
//! Daml-LF to plain Lean 4, with no Veil and no Quint in between
//! (docs/design/131-plain-lean.md).

use anyhow::{Context, Result};
use crate::archive::{load_dalf, LoadedPackage};
use crate::ctx::QName;
use crate::dar::read_dar;
use crate::proto::daml_lf_2 as lf;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;


/// An absolute reference: package id, module, name.
type Key = (String, String, String);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Node {
    Ty(Key),
    Syn(Key),
    Val(Key),
    Create(Key),
    Fetch(Key),
    Exercise(Key, String),
    Precond(Key),
    Ledger,
}

struct World<'a> {
    pkgs: BTreeMap<String, &'a LoadedPackage>,
    names: std::cell::RefCell<HashMap<(char, Key), String>>,
    taken: std::cell::RefCell<HashMap<String, (char, Key)>>,
    main: String,
    templates: Vec<Key>,
    builtins: std::cell::RefCell<BTreeSet<String>>,
    unsupported: std::cell::RefCell<BTreeMap<String, usize>>,
    /// Synonyms of struct types (type-class dictionaries), by sorted field names.
    structs: std::cell::RefCell<Option<HashMap<Vec<String>, Vec<(String, Vec<String>, TT)>>>>,
    /// Dictionary fields some reached code projects.
    projected: BTreeSet<String>,
    seen_proj: std::cell::RefCell<BTreeSet<String>>,
    syn_src: std::cell::RefCell<HashMap<String, Key>>,
    /// Synonyms reached only through an anonymous struct type.
    used_syns: std::cell::RefCell<BTreeSet<Key>>,
    /// While emitting one recursive component: its dictionaries (inlined, cut) and all its values.
    cut: std::cell::RefCell<Option<(BTreeSet<Key>, BTreeSet<Key>)>>,
    cur_syns: std::cell::RefCell<BTreeSet<Key>>,
    /// Struct types no synonym names, by their sorted field names: each becomes a
    /// generated structure whose parameters are the field types.
    anon_structs: std::cell::RefCell<BTreeSet<Vec<String>>>,
    /// Whether evaluating a top-level value that is not a function can fail.
    caf_errors: std::cell::RefCell<HashMap<Key, bool>>,
    /// Reached values the DAR does not define: the translation fails on any.
    missing: std::cell::RefCell<BTreeSet<Key>>,
    /// Unsupported constructs written so far, for their labels.
    sites: std::cell::RefCell<usize>,
}

fn abs(q: &QName, cur: &str) -> Key {
    q.absolute(cur)
}

fn esc(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            // Lean's string literals know `\xHH` and `\uHHHH`; any other character is
            // written as itself (the file is UTF-8).
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                let _ = write!(o, "\\x{:02x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

#[derive(Clone, Debug, PartialEq)]
enum TT {
    V(String, Vec<TT>),
    C(String, Vec<TT>),
    Arrow(Box<TT>, Box<TT>),
    Forall(Vec<(String, String)>, Box<TT>),
    Struct(Vec<(String, TT)>),
    Nat(i64),
}

/// The instance a type binder of kind `k` carries: `LF.Abort` of the variable, or of
/// its application for a type constructor whose parameters are all `Type`.
fn abort_inst(n: &str, k: &str) -> Option<String> {
    if k == "Type" {
        return Some(format!("[LF.Abort {n}]"));
    }
    let inner = k.strip_prefix('(')?.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(" → ").collect();
    if parts.len() >= 2 && parts.iter().all(|p| *p == "Type") {
        let xs: Vec<String> = (1..parts.len()).map(|i| format!("x{i}")).collect();
        return Some(format!("[∀ {}, LF.Abort ({n} {})]", xs.join(" "), xs.join(" ")));
    }
    None
}

/// A term of type `t` that aborts when applied: lambdas down to a type with an `LF.Abort` instance.
fn abort_term(t: &TT) -> String {
    match t {
        TT::Arrow(_, b) => format!("(fun _ => {})", abort_term(b)),
        TT::Forall(vs, b) => {
            let bs: Vec<String> = vs
                .iter()
                .map(|(n, k)| match abort_inst(n, k) {
                    Some(i) => format!("({n} : {k}) {i}"),
                    None => format!("({n} : {k})"),
                })
                .collect();
            format!("(fun {} => {})", bs.join(" "), abort_term(b))
        }
        _ => "LF.Abort.abort".into(),
    }
}

fn render(t: &TT) -> String {
    let app = |h: &str, xs: &[TT]| {
        if xs.is_empty() { h.to_string() } else { format!("({} {})", h, xs.iter().map(render).collect::<Vec<_>>().join(" ")) }
    };
    match t {
        // The prelude's map and function synonyms, expanded: Lean's kernel accepts a type
        // nested in its own constructors through `List` and `×`, not through a synonym.
        TT::C(h, xs) if h == "LF.TextMap" && xs.len() == 1 => format!("(List (String × {}))", render(&xs[0])),
        TT::C(h, xs) if h == "LF.GenMap" && xs.len() == 2 => format!("(List ({} × {}))", render(&xs[0]), render(&xs[1])),
        TT::C(h, xs) if h == "LF.Arrow" && xs.len() == 2 => format!("({} → {})", render(&xs[0]), render(&xs[1])),
        TT::V(h, xs) | TT::C(h, xs) => app(h, xs),
        TT::Arrow(a, b) => format!("({} → {})", render(a), render(b)),
        TT::Forall(vs, b) => {
            let bs: Vec<String> = vs
                .iter()
                .map(|(n, k)| match abort_inst(n, k) {
                    Some(i) => format!("({n} : {k}) → {i}"),
                    None => format!("({n} : {k})"),
                })
                .collect();
            format!("({} → {})", bs.join(" → "), render(b))
        }
        TT::Struct(_) => "LF.UnknownType".into(),
        TT::Nat(n) => n.to_string(),
    }
}

/// `t` with its type variables replaced by `map`; None where a replaced variable is
/// applied to arguments.
fn subst_tt(t: &TT, map: &HashMap<String, TT>) -> Option<TT> {
    let all = |xs: &[TT], map: &HashMap<String, TT>| xs.iter().map(|x| subst_tt(x, map)).collect::<Option<Vec<_>>>();
    Some(match t {
        TT::V(h, xs) if map.contains_key(h) => {
            if !xs.is_empty() {
                return None;
            }
            map[h].clone()
        }
        TT::V(h, xs) => TT::V(h.clone(), all(xs, map)?),
        TT::C(h, xs) => TT::C(h.clone(), all(xs, map)?),
        TT::Arrow(a, b) => TT::Arrow(Box::new(subst_tt(a, map)?), Box::new(subst_tt(b, map)?)),
        TT::Forall(vs, b) => {
            let mut inner = map.clone();
            for (v, _) in vs {
                inner.remove(v);
            }
            TT::Forall(vs.clone(), Box::new(subst_tt(b, &inner)?))
        }
        TT::Struct(fs) => TT::Struct(fs.iter().map(|(n, t)| Some((n.clone(), subst_tt(t, map)?))).collect::<Option<Vec<_>>>()?),
        TT::Nat(n) => TT::Nat(*n),
    })
}

/// Match `pat` (with parameters `params`) against `tgt`, binding parameters.
fn tmatch(pat: &TT, tgt: &TT, params: &BTreeSet<String>, binds: &mut HashMap<String, TT>, ren: &HashMap<String, String>) -> bool {
    let bind = |binds: &mut HashMap<String, TT>, x: &str, v: TT| match binds.get(x) {
        Some(old) => *old == v,
        None => {
            binds.insert(x.to_string(), v);
            true
        }
    };
    match (pat, tgt) {
        (TT::V(x, pa), _) if params.contains(x) && !ren.contains_key(x) => {
            if pa.is_empty() {
                return bind(binds, x, tgt.clone());
            }
            let (head, ta): (Box<dyn Fn(Vec<TT>) -> TT>, &Vec<TT>) = match tgt {
                TT::C(h, ta) => {
                    let h = h.clone();
                    (Box::new(move |xs| TT::C(h.clone(), xs)), ta)
                }
                TT::V(h, ta) => {
                    let h = h.clone();
                    (Box::new(move |xs| TT::V(h.clone(), xs)), ta)
                }
                _ => return false,
            };
            if ta.len() < pa.len() {
                return false;
            }
            let k = ta.len() - pa.len();
            if !bind(binds, x, head(ta[..k].to_vec())) {
                return false;
            }
            pa.iter().zip(&ta[k..]).all(|(p, t)| tmatch(p, t, params, binds, ren))
        }
        (TT::V(x, pa), TT::V(y, ta)) => {
            ren.get(x).map(|r| r == y).unwrap_or(x == y)
                && pa.len() == ta.len()
                && pa.iter().zip(ta).all(|(p, t)| tmatch(p, t, params, binds, ren))
        }
        (TT::C(h, pa), TT::C(g, ta)) => h == g && pa.len() == ta.len() && pa.iter().zip(ta).all(|(p, t)| tmatch(p, t, params, binds, ren)),
        (TT::Arrow(a, b), TT::Arrow(c, d)) => tmatch(a, c, params, binds, ren) && tmatch(b, d, params, binds, ren),
        (TT::Forall(pv, pb), TT::Forall(tv, tb)) => {
            if pv.len() != tv.len() {
                return false;
            }
            let mut ren2 = ren.clone();
            for ((a, ka), (b, kb)) in pv.iter().zip(tv) {
                if ka != kb {
                    return false;
                }
                ren2.insert(a.clone(), b.clone());
            }
            tmatch(pb, tb, params, binds, &ren2)
        }
        (TT::Struct(pf), TT::Struct(tf)) => {
            pf.len() == tf.len() && pf.iter().zip(tf).all(|((a, p), (b, t))| a == b && tmatch(p, t, params, binds, ren))
        }
        (TT::Nat(a), TT::Nat(b)) => a == b,
        _ => false,
    }
}

/// The generated structure for a struct type with these (sorted) field names.
fn anon_struct_name(names: &[String]) -> String {
    format!("LF.{}", id(&format!("struct:{}", names.join(","))))
}

/// The generated structures for struct types no synonym names: one parameter per field,
/// every field with an aborting default, like a dictionary's.
fn emit_anon_structs(names: &BTreeSet<Vec<String>>) -> String {
    let mut out = String::new();
    for fs in names {
        // TEXTMAP_TO_LIST's entries: the prelude has it.
        if fs == &["key".to_string(), "value".to_string()] {
            continue;
        }
        let n = anon_struct_name(fs);
        let ps: Vec<String> = (0..fs.len()).map(|i| format!("(t{i} : Type) [LF.Abort t{i}]")).collect();
        let _ = writeln!(out, "structure {n} {} where", ps.join(" "));
        if fs.is_empty() {
            out.push_str("  mk ::\n");
        }
        for (i, f) in fs.iter().enumerate() {
            let _ = writeln!(out, "  {} : t{i} := LF.Abort.abort", id(f));
        }
        let bs: Vec<String> = (0..fs.len()).map(|i| format!("{{t{i} : Type}} [LF.Abort t{i}]")).collect();
        let args: Vec<String> = (0..fs.len()).map(|i| format!("t{i}")).collect();
        let head = if args.is_empty() { n.clone() } else { format!("({n} {})", args.join(" ")) };
        let _ = writeln!(out, "instance {} : LF.Abort {head} := LF.Abort.hiding {{}}\n", bs.join(" "));
    }
    out
}

/// A Lean identifier for any string.
/// Names the translation writes itself in code that holds Daml's variables: a Daml name
/// equal to one is renamed (with a `'`, which Daml names cannot hold), because quoting it,
/// `«true»`, is the same identifier and would capture the translation's own `true`.
const WRITTEN_NAMES: &[&str] = &["true", "false", "none", "some", "ubind", "upure", "ufail", "ugetTime"];

fn id(s: &str) -> String {
    if WRITTEN_NAMES.contains(&s) {
        return format!("«{s}'»");
    }
    let plain = !s.is_empty()
        && s.chars().next().unwrap().is_ascii_alphabetic()
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !LEAN_KEYWORDS.contains(&s);
    if plain {
        s.to_string()
    } else {
        format!("«{}»", s.replace('«', "<").replace('»', ">"))
    }
}

const LEAN_KEYWORDS: &[&str] = &[
    "fun", "let", "in", "match", "with", "do", "if", "then", "else", "end", "by", "at", "from", "have",
    "show", "where", "open", "namespace", "section", "def", "theorem", "structure", "inductive", "class",
    "instance", "deriving", "mutual", "return", "for", "unless", "this", "Type", "Prop", "Sort", "import",
    "default", "abort", "pure", "bind", "self", "arg", "cid", "l", "fail",
    "meta", "opaque", "axiom", "variable", "universe", "macro", "syntax", "notation", "private", "protected",
    "partial", "noncomputable", "unsafe", "local", "scoped", "attribute", "example", "abbrev", "using",
    "termination_by", "decreasing_by", "calc", "suffices", "obtain", "nomatch", "nofun", "forall", "exists",
    "extends", "export", "omit", "include", "prefix", "infix", "infixl", "infixr", "postfix", "elab",
    "public", "module",
];

impl<'a> World<'a> {
    fn pkg(&self, id: &str) -> &'a LoadedPackage {
        self.pkgs.get(id).copied().unwrap_or_else(|| panic!("package {id} not loaded"))
    }

    fn module(&self, k: &Key) -> Option<&'a lf::Module> {
        let p = self.pkg(&k.0);
        p.pkg.modules.iter().find(|m| p.dname(m.name_interned_dname) == k.1)
    }

    fn data_type(&self, k: &Key) -> Option<&'a lf::DefDataType> {
        let p = self.pkg(&k.0);
        self.module(k)?.data_types.iter().find(|d| p.dname(d.name_interned_dname) == k.2)
    }

    fn synonym(&self, k: &Key) -> Option<&'a lf::DefTypeSyn> {
        let p = self.pkg(&k.0);
        self.module(k)?.synonyms.iter().find(|d| p.dname(d.name_interned_dname) == k.2)
    }

    /// Is `k` one of `ERROR_FUNCTIONS` whose body, under its type and value lambdas and
    /// `let`s, is a `throw`, the `ERROR` builtin, or another of them (`depth` levels)?
    fn always_errors(&self, k: &Key, depth: u32) -> bool {
        use lf::expr::Sum as S;
        if depth == 0 || !ERROR_FUNCTIONS.contains(&(k.1.as_str(), k.2.as_str())) {
            return false;
        }
        let Some(e) = self.value(k).and_then(|v| v.expr.as_ref()) else { return false };
        let p = self.pkg(&k.0);
        let mut e = p.expr(e);
        loop {
            let next = match e.sum.as_ref() {
                Some(S::TyAbs(a)) => a.body.as_deref(),
                Some(S::Abs(a)) => a.body.as_deref(),
                Some(S::Let(b)) => b.body.as_deref(),
                _ => break,
            };
            let Some(n) = next else { return false };
            e = p.expr(n);
        }
        match e.sum.as_ref() {
            Some(S::Throw(_)) => true,
            _ => match p.app_spine(e).0.sum.as_ref() {
                Some(S::Builtin(b)) => *b == lf::BuiltinFunction::Error as i32,
                Some(S::Val(v)) => self.always_errors(&abs(&p.value_ref(v), &p.id), depth - 1),
                _ => false,
            },
        }
    }

    fn value(&self, k: &Key) -> Option<&'a lf::DefValue> {
        let p = self.pkg(&k.0);
        self.module(k)?
            .values
            .iter()
            .find(|v| v.name_with_type.as_ref().map(|n| p.dname(n.name_interned_dname)) == Some(k.2.clone()))
    }

    fn template(&self, k: &Key) -> Option<&'a lf::DefTemplate> {
        let p = self.pkg(&k.0);
        self.module(k)?.templates.iter().find(|t| p.dname(t.tycon_interned_dname) == k.2)
    }

    /// The Lean name of a definition, unique across packages.
    fn name(&self, kind: char, k: &Key) -> String {
        if let Some(n) = self.names.borrow().get(&(kind, k.clone())) {
            return id(n);
        }
        let base = match kind {
            'c' => format!("create:{}:{}", k.1, k.2),
            'f' => format!("fetch:{}:{}", k.1, k.2),
            'p' => format!("precond:{}:{}", k.1, k.2),
            _ => format!("{}:{}", k.1, k.2),
        };
        let mut n = base.clone();
        if let Some(other) = self.taken.borrow().get(&n) {
            if other != &(kind, k.clone()) {
                n = format!("{base}@{}", &k.0[..8]);
            }
        }
        self.taken.borrow_mut().insert(n.clone(), (kind, k.clone()));
        self.names.borrow_mut().insert((kind, k.clone()), n.clone());
        id(&n)
    }

    /// The synonym a struct type with these fields expands from, applied to its arguments.
    fn resolve_struct(&self, fs: &[(String, TT)]) -> Option<TT> {
        if self.structs.borrow().is_none() {
            let mut idx: HashMap<Vec<String>, Vec<(String, Vec<String>, TT)>> = HashMap::new();
            for (pid, p) in &self.pkgs {
                for m in &p.pkg.modules {
                    let mname = p.dname(m.name_interned_dname);
                    for syn in &m.synonyms {
                        let Some(t) = syn.r#type.as_ref() else { continue };
                        if !matches!(p.ty(t).sum, Some(lf::r#type::Sum::Struct(_))) {
                            continue;
                        }
                        // Converting may resolve nested structs, which needs the index: build lazily
                        // without recursion by indexing the raw field names first.
                        let lf::r#type::Sum::Struct(st) = p.ty(t).sum.as_ref().unwrap() else { unreachable!() };
                        let mut names: Vec<String> = st.fields.iter().map(|f| p.id(f.field_interned_str)).collect();
                        names.sort();
                        let key = (pid.clone(), mname.clone(), p.dname(syn.name_interned_dname));
                        let params: Vec<String> = syn.params.iter().map(|v| id(&p.id(v.var_interned_str))).collect();
                        idx.entry(names).or_default().push((self.name('s', &key), params, TT::Nat(-1)));
                        // Remember where to convert the body later.
                        self.syn_src.borrow_mut().insert(self.name('s', &key), key);
                    }
                }
            }
            // In a fixed order, so that the synonym a struct type resolves to does not
            // depend on the order packages are stored in.
            for v in idx.values_mut() {
                v.sort_by(|a, b| a.0.cmp(&b.0));
            }
            *self.structs.borrow_mut() = Some(idx);
        }
        let mut names: Vec<String> = fs.iter().map(|(n, _)| n.clone()).collect();
        names.sort();
        let cands = self.structs.borrow().as_ref().unwrap().get(&names).cloned().unwrap_or_default();
        let tgt = TT::Struct(fs.to_vec());
        for (sname, params, body) in cands {
            // A synonym whose body is being converted (it holds a struct with the same
            // field names) is no candidate for itself.
            if body == TT::Nat(-2) {
                continue;
            }
            let body = if body == TT::Nat(-1) {
                if let Some(v) = self.structs.borrow_mut().as_mut().unwrap().get_mut(&names) {
                    for e in v.iter_mut() {
                        if e.0 == sname {
                            e.2 = TT::Nat(-2);
                        }
                    }
                }
                let key = self.syn_src.borrow()[&sname].clone();
                let syn = self.synonym(&key).unwrap();
                let tr = Tr::new(self, &key.0);
                let lf::r#type::Sum::Struct(st) = tr.p.ty(syn.r#type.as_ref().unwrap()).sum.as_ref().unwrap() else { unreachable!() };
                let b = TT::Struct(
                    st.fields.iter().map(|f| (tr.p.id(f.field_interned_str), f.r#type.as_ref().map(|t| tr.tt(t)).unwrap_or(TT::C("Unit".into(), vec![])))).collect(),
                );
                if let Some(v) = self.structs.borrow_mut().as_mut().unwrap().get_mut(&names) {
                    for e in v.iter_mut() {
                        if e.0 == sname {
                            e.2 = b.clone();
                        }
                    }
                }
                b
            } else {
                body
            };
            let ps: BTreeSet<String> = params.iter().cloned().collect();
            let mut binds = HashMap::new();
            if tmatch(&body, &tgt, &ps, &mut binds, &HashMap::new()) && params.iter().all(|p| binds.contains_key(p)) {
                self.used_syns.borrow_mut().insert(self.syn_src.borrow()[&sname].clone());
                self.cur_syns.borrow_mut().insert(self.syn_src.borrow()[&sname].clone());
                return Some(TT::C(sname, params.iter().map(|p| binds[p].clone()).collect()));
            }
        }
        None
    }

    /// A dictionary of a recursive component, written out in place with only the methods
    /// that do not lead back into the component (the others are `LF.unsupported`, opaque).
    fn cut_dict(&self, k: &Key, comp: &BTreeSet<Key>) -> String {
        use lf::expr::Sum as S;
        let v = self.value(k).unwrap();
        let mut tr = Tr::new(self, &k.0);
        let p = tr.p;
        // Peel the type abstractions of a parametric dictionary.
        let mut e = p.expr(v.expr.as_ref().unwrap());
        let mut binders = Vec::new();
        loop {
            match e.sum.as_ref() {
                Some(S::TyAbs(a)) => {
                    binders.extend(a.param.iter().map(|x| tr.tvar(x)));
                    e = p.expr(a.body.as_ref().unwrap());
                }
                Some(S::Abs(a)) => {
                    binders.extend(a.param.iter().map(|x| format!("({} : {})", tr.var(x.var_interned_str), x.r#type.as_ref().map(|t| tr.ty(t)).unwrap_or("_".into()))));
                    e = p.expr(a.body.as_ref().unwrap());
                }
                _ => break,
            }
        }
        let Some(S::StructCon(sc)) = e.sum.as_ref() else { unreachable!() };
        let mut fs = Vec::new();
        for f in &sc.fields {
            let n = p.id(f.field_interned_str);
            if !self.projected.contains(&n) {
                continue;
            }
            let Some(fe) = &f.expr else { continue };
            let mut r = BTreeSet::new();
            let mut seen = BTreeSet::new();
            refs_expr(p, fe, &mut r, &self.projected, &mut seen);
            if r.iter().any(|x| matches!(x, Node::Val(y) if comp.contains(y))) {
                // An opaque method, not the field's aborting default: an update method
                // that always failed would drop behaviour.
                fs.push(format!("{} := {}", id(&n), tr.unsupported("dictionary method cut from a cycle", fe)));
                continue;
            }
            fs.push(format!("{} := {}", id(&n), tr.expr(fe)));
        }
        let mut ty = v.name_with_type.as_ref().and_then(|n| n.r#type.as_ref()).map(|t| tr.tt(t)).unwrap_or(TT::C("_".into(), vec![]));
        if !binders.is_empty() {
            // The struct's own type: under the foralls and the arrows of the parameters.
            let ty = loop {
                ty = match ty {
                    TT::Forall(_, b) => *b,
                    TT::Arrow(_, b) => *b,
                    t => break t,
                };
            };
            format!("(fun {} => ({{ {} }} : {}))", binders.join(" "), fs.join(", "), render(&ty))
        } else {
            format!("({{ {} }} : {})", fs.join(", "), render(&ty))
        }
    }

    fn is_dict(&self, k: &Key) -> bool {
        let Some(v) = self.value(k) else { return false };
        let p = self.pkg(&k.0);
        let Some(mut e) = v.expr.as_ref().map(|e| p.expr(e)) else { return false };
        loop {
            match e.sum.as_ref() {
                Some(lf::expr::Sum::TyAbs(a)) => e = p.expr(a.body.as_ref().unwrap()),
                Some(lf::expr::Sum::Abs(a)) => e = p.expr(a.body.as_ref().unwrap()),
                _ => break,
            }
        }
        matches!(e.sum.as_ref(), Some(lf::expr::Sum::StructCon(_)))
    }

    fn exercise_name(&self, t: &Key, c: &str) -> String {
        id(&format!("exercise:{}:{}.{}", t.1, t.2, c))
    }

    fn body_name(&self, t: &Key, c: &str) -> String {
        id(&format!("body:{}:{}.{}", t.1, t.2, c))
    }

    /// The fields of struct synonym `k` applied to `args`, or None when `k` is not a
    /// struct synonym (or takes a parameter of a higher kind).
    fn synonym_struct(&self, k: &Key, args: &[TT]) -> Option<Vec<(String, TT)>> {
        let syn = self.synonym(k)?;
        let tr = Tr::new(self, &k.0);
        let lf::r#type::Sum::Struct(st) = tr.p.ty(syn.r#type.as_ref()?).sum.as_ref()? else { return None };
        if syn.params.len() != args.len() {
            return None;
        }
        let map: HashMap<String, TT> = syn.params.iter().map(|v| id(&tr.p.id(v.var_interned_str))).zip(args.iter().cloned()).collect();
        let mut out = Vec::new();
        for f in &st.fields {
            let t = f.r#type.as_ref().map(|t| tr.tt(t)).unwrap_or(TT::C("Unit".into(), vec![]));
            out.push((tr.p.id(f.field_interned_str), subst_tt(&t, &map)?));
        }
        Some(out)
    }

    /// Can evaluating top-level value `k` fail? Only for a value that is not a function;
    /// a value whose evaluation reaches itself again counts as not failing there.
    fn caf_may_error(&self, k: &Key) -> bool {
        if let Some(b) = self.caf_errors.borrow().get(k) {
            return *b;
        }
        let Some(e) = self.value(k).and_then(|v| v.expr.as_ref()) else { return false };
        let tr = Tr::new(self, &k.0);
        let e = tr.p.expr(e);
        if matches!(e.sum.as_ref(), Some(lf::expr::Sum::Abs(_)) | Some(lf::expr::Sum::TyAbs(_))) {
            self.caf_errors.borrow_mut().insert(k.clone(), false);
            return false;
        }
        self.caf_errors.borrow_mut().insert(k.clone(), false);
        let r = tr.may_error(e);
        self.caf_errors.borrow_mut().insert(k.clone(), r);
        r
    }

    fn unsupported(&self, what: &str) -> String {
        *self.unsupported.borrow_mut().entry(what.to_string()).or_default() += 1;
        format!("(LF.unsupported {} ())", esc(&self.site(what)))
    }

    /// The label of one unsupported construct: its kind and a number of its own, so that
    /// two different constructs with the same arguments are different opaque values.
    fn site(&self, what: &str) -> String {
        let mut n = self.sites.borrow_mut();
        *n += 1;
        format!("{what} #{n}")
    }
}

/// Standard library functions that raise an error whatever their arguments: module, name.
const ERROR_FUNCTIONS: &[(&str, &str)] = &[
    ("GHC.Err", "error"),
    ("GHC.Err", "errorWithoutStackTrace"),
    ("GHC.Err", "undefined"),
    ("Control.Exception.Base", "patError"),
    ("Control.Exception.Base", "recSelError"),
    ("Control.Exception.Base", "nonExhaustiveGuardsError"),
    ("Control.Exception.Base", "recConError"),
    ("Control.Exception.Base", "noMethodBindingError"),
];

/// How a case's alternatives are translated: as pure values, as updates returning the
/// value (`lifted`), or as updates.
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Pure,
    Lifted,
    Update,
}

/// Translation of one package's types and expressions.
struct Tr<'w, 'a> {
    w: &'w World<'a>,
    p: &'a LoadedPackage,
    /// Variables bound to a destructured record: var -> field -> Lean name.
    fields: Vec<(String, BTreeMap<String, String>)>,
    in_precond: bool,
    /// Variables a `let y = x` made aliases: (y, x).
    aliases: Vec<(String, String)>,
    /// Parts of an expression already bound to a variable by `strict_bind`.
    subst: HashMap<*const lf::Expr, String>,
    fresh: usize,
    /// The body of the value being translated, when it is an update under the value's
    /// parameters.
    update_at: Option<*const lf::Expr>,
}

impl<'w, 'a> Tr<'w, 'a> {
    fn new(w: &'w World<'a>, pkg: &str) -> Self {
        Tr { w, p: w.pkg(pkg), fields: Vec::new(), in_precond: false, aliases: Vec::new(), subst: HashMap::new(), fresh: 0, update_at: None }
    }

    fn key_tc(&self, t: Option<&lf::TypeConId>) -> Key {
        abs(&self.p.tycon(t), &self.p.id)
    }

    fn kind(&self, k: &lf::Kind) -> String {
        use lf::kind::Sum as K;
        match self.p.kind(k).sum.as_ref() {
            Some(K::Star(_)) | None => "Type".into(),
            Some(K::Nat(_)) => "Nat".into(),
            Some(K::Arrow(a)) => {
                let mut parts: Vec<String> = a.params.iter().map(|x| self.kind(x)).collect();
                parts.push(a.result.as_deref().map(|r| self.kind(r)).unwrap_or("Type".into()));
                format!("({})", parts.join(" → "))
            }
            Some(K::InternedKind(_)) => unreachable!(),
        }
    }

    /// A type binder of a value: a `Type` variable also gets an `LF.Abort` instance,
    /// so that `error` and `throw` at that type can be written.
    fn tvar(&self, v: &lf::TypeVarWithKind) -> String {
        let n = id(&self.p.id(v.var_interned_str));
        let k = v.kind.as_ref().map(|k| self.kind(k)).unwrap_or("Type".into());
        match abort_inst(&n, &k) {
            Some(i) => format!("({n} : {k}) {i}"),
            None => format!("({n} : {k})"),
        }
    }

    /// A type binder of a data type: no instance.
    fn tparam(&self, v: &lf::TypeVarWithKind) -> String {
        format!("({} : {})", id(&self.p.id(v.var_interned_str)), v.kind.as_ref().map(|k| self.kind(k)).unwrap_or("Type".into()))
    }

    fn builtin_ty(&self, b: i32) -> String {
        use lf::BuiltinType as B;
        match B::try_from(b) {
            Ok(B::Unit) => "Unit".into(),
            Ok(B::Bool) => "Bool".into(),
            Ok(B::Int64) => "Int".into(),
            Ok(B::Date) => "LF.Date".into(),
            Ok(B::Timestamp) => "LF.Timestamp".into(),
            Ok(B::Numeric) => "LF.Numeric".into(),
            Ok(B::Party) => "LF.Party".into(),
            Ok(B::Text) => "String".into(),
            Ok(B::ContractId) => "LF.ContractId".into(),
            Ok(B::Optional) => "Option".into(),
            Ok(B::List) => "List".into(),
            Ok(B::Genmap) => "LF.GenMap".into(),
            Ok(B::Textmap) => "LF.TextMap".into(),
            Ok(B::Update) => "Update".into(),
            Ok(B::Arrow) => "LF.Arrow".into(),
            Ok(B::Any) => "LF.Any".into(),
            Ok(B::TypeRep) => "LF.TypeRep".into(),
            Ok(B::AnyException) => "LF.AnyException".into(),
            Ok(other) => format!("LF.{}", other.as_str_name()),
            Err(_) => "LF.UnknownType".into(),
        }
    }

    fn ty(&self, t: &lf::Type) -> String {
        render(&self.tt(t))
    }

    /// Normalise an LF type: applications flattened, arrows explicit, heads named,
    /// and an anonymous struct replaced by the synonym it expands from.
    fn tt(&self, t: &lf::Type) -> TT {
        use lf::r#type::Sum as T;
        let t = self.p.ty(t);
        let args = |a: &[lf::Type]| a.iter().map(|x| self.tt(x)).collect::<Vec<_>>();
        match t.sum.as_ref() {
            None => TT::C("LF.UnknownType".into(), vec![]),
            Some(T::Var(v)) => TT::V(id(&self.p.id(v.var_interned_str)), args(&v.args)),
            Some(T::Con(c)) => TT::C(self.w.name('t', &self.key_tc(c.tycon.as_ref())), args(&c.args)),
            Some(T::Syn(s)) => {
                let s_id = s.tysyn.as_ref().unwrap();
                let q = abs(&self.p.qname(s_id.module.as_ref(), s_id.name_interned_dname), &self.p.id);
                let a = args(&s.args);
                // A struct synonym is written as the synonym its struct resolves to, as an
                // anonymous struct type is: two packages (two versions of daml-stdlib) can
                // each have one with the same struct, which Daml-LF treats as one type.
                if let Some(t) = self.w.synonym_struct(&q, &a) {
                    if let Some(r) = self.w.resolve_struct(&t) {
                        return r;
                    }
                }
                TT::C(self.w.name('s', &q), a)
            }
            Some(T::Builtin(b)) => {
                let a = args(&b.args);
                if b.builtin == lf::BuiltinType::Arrow as i32 && a.len() == 2 {
                    TT::Arrow(Box::new(a[0].clone()), Box::new(a[1].clone()))
                } else {
                    TT::C(self.builtin_ty(b.builtin), a)
                }
            }
            Some(T::Forall(f)) => {
                let vs: Vec<(String, String)> = f
                    .vars
                    .iter()
                    .map(|v| (id(&self.p.id(v.var_interned_str)), v.kind.as_ref().map(|k| self.kind(k)).unwrap_or("Type".into())))
                    .collect();
                TT::Forall(vs, Box::new(f.body.as_deref().map(|b| self.tt(b)).unwrap_or(TT::C("Unit".into(), vec![]))))
            }
            Some(T::Struct(st)) => {
                let fs: Vec<(String, TT)> = st
                    .fields
                    .iter()
                    .map(|f| (self.p.id(f.field_interned_str), f.r#type.as_ref().map(|t| self.tt(t)).unwrap_or(TT::C("Unit".into(), vec![]))))
                    .collect();
                match self.w.resolve_struct(&fs) {
                    Some(t) => t,
                    // A struct no synonym names, such as TEXTMAP_TO_LIST's entries: a
                    // generated structure over the field types, unless a field is
                    // polymorphic (it would not fit a `Type` parameter).
                    None if !fs.iter().any(|(_, t)| matches!(t, TT::Forall(..))) => {
                        let mut fs = fs;
                        fs.sort_by(|a, b| a.0.cmp(&b.0));
                        let names: Vec<String> = fs.iter().map(|(n, _)| n.clone()).collect();
                        let name = anon_struct_name(&names);
                        self.w.anon_structs.borrow_mut().insert(names);
                        TT::C(name, fs.into_iter().map(|(_, t)| t).collect())
                    }
                    None => {
                        *self.w.unsupported.borrow_mut().entry("polymorphic struct type".into()).or_default() += 1;
                        TT::Struct(fs)
                    }
                }
            }
            Some(T::Nat(n)) => TT::Nat(*n),
            Some(T::Tapp(a)) => {
                let l = self.tt(a.lhs.as_deref().unwrap());
                let r = self.tt(a.rhs.as_deref().unwrap());
                match l {
                    TT::C(h, mut xs) => {
                        if h == "LF.Arrow" && xs.len() == 1 {
                            TT::Arrow(Box::new(xs.remove(0)), Box::new(r))
                        } else {
                            xs.push(r);
                            TT::C(h, xs)
                        }
                    }
                    TT::V(h, mut xs) => {
                        xs.push(r);
                        TT::V(h, xs)
                    }
                    other => TT::C(format!("({})", render(&other)), vec![r]),
                }
            }
            Some(T::InternedType(_)) => unreachable!(),
        }
    }

    /// An opaque value for a construct the translation does not support: a function of the
    /// construct's free variables (and, through its type, of the type variables in scope),
    /// so that a proof cannot use that two uses with different arguments are equal.
    fn unsupported(&self, what: &str, e: &lf::Expr) -> String {
        let mut vs = BTreeSet::new();
        free_vars(self.p, e, &mut vs);
        let mut args: Vec<String> = Vec::new();
        let vs: BTreeSet<String> = vs.iter().map(|v| self.resolve(v)).collect();
        for v in vs {
            // A record variable destructured into its fields is not bound itself in Lean.
            match self.fields.iter().rev().find(|(x, _)| *x == v) {
                Some((_, m)) => args.extend(m.values().cloned()),
                None => args.push(id(&v)),
            }
        }
        *self.w.unsupported.borrow_mut().entry(what.to_string()).or_default() += 1;
        let args = match args.len() {
            0 => "()".to_string(),
            1 => args.remove(0),
            _ => format!("({})", args.join(", ")),
        };
        format!("(LF.unsupported {} {args})", esc(&self.w.site(what)))
    }

    fn var(&self, i: i32) -> String {
        id(&self.resolve(&self.p.id(i)))
    }

    fn opt(&mut self, e: &Option<Box<lf::Expr>>) -> String {
        match e {
            Some(e) => self.expr(e),
            None => self.w.unsupported("missing expression"),
        }
    }

    fn numeric_lit(s: &str) -> String {
        // "123.4500000000" -> scaled integer 1234500000000
        let neg = s.starts_with('-');
        let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
        let v = digits.trim_start_matches('0');
        let v = if v.is_empty() { "0" } else { v };
        if neg {
            format!("(-{v} : Int)")
        } else {
            format!("({v} : Int)")
        }
    }

    fn lit(&self, l: &lf::BuiltinLit) -> String {
        use lf::builtin_lit::Sum as L;
        match l.sum.as_ref() {
            Some(L::Int64(i)) => format!("({i} : Int)"),
            Some(L::NumericInternedStr(i)) => Self::numeric_lit(self.p.s(*i)),
            Some(L::TextInternedStr(i)) => esc(self.p.s(*i)),
            Some(L::Timestamp(t)) => format!("({t} : Int)"),
            Some(L::Date(d)) => format!("({d} : Int)"),
            Some(L::RoundingMode(r)) => format!("(LF.RoundingMode.ofNat {r})"),
            Some(L::FailureCategory(c)) => format!("({c} : Nat)"),
            None => self.w.unsupported("literal"),
        }
    }

    fn builtin(&self, b: i32) -> String {
        if let Some(n) = missing_builtin(b) {
            return self.w.unsupported(&format!("builtin {n}"));
        }
        let n = lf::BuiltinFunction::try_from(b).map(|b| b.as_str_name().to_string()).unwrap_or("UNKNOWN".into());
        self.w.builtins.borrow_mut().insert(n.clone());
        format!("LF.{n}")
    }

    /// Is every use of variable `v` in `e` a record projection `T.f v`?
    fn only_projected(&self, e: &lf::Expr, v: &str) -> bool {
        use lf::expr::Sum as S;
        let e = self.p.expr(e);
        match e.sum.as_ref() {
            Some(S::VarInternedStr(x)) => self.p.id(*x) != v,
            Some(S::RecProj(r)) => match r.record.as_deref().map(|x| self.p.expr(x).sum.as_ref()) {
                Some(Some(S::VarInternedStr(x))) if self.p.id(*x) == v => true,
                _ => self.p.children(e).iter().all(|c| self.only_projected(c, v)),
            },
            _ => self.p.children(e).iter().all(|c| self.only_projected(c, v)),
        }
    }

    fn record_fields(&self, k: &Key) -> Option<Vec<String>> {
        let w = self.w;
        let d = w.data_type(k)?;
        let p = w.pkg(&k.0);
        match d.data_cons.as_ref()? {
            lf::def_data_type::DataCons::Record(r) => Some(r.fields.iter().map(|f| p.id(f.field_interned_str)).collect()),
            _ => None,
        }
    }

    /// The record type a variant constructor carries, if it is one.
    fn variant_arg_record(&self, k: &Key, con: &str) -> Option<Key> {
        let w = self.w;
        let d = w.data_type(k)?;
        let p = w.pkg(&k.0);
        let lf::def_data_type::DataCons::Variant(v) = d.data_cons.as_ref()? else { return None };
        let f = v.fields.iter().find(|f| p.id(f.field_interned_str) == con)?;
        let t = p.ty(f.r#type.as_ref()?);
        match t.sum.as_ref()? {
            lf::r#type::Sum::Con(c) => {
                let rk = abs(&p.tycon(c.tycon.as_ref()), &p.id);
                w.data_type(&rk).and_then(|d| matches!(d.data_cons, Some(lf::def_data_type::DataCons::Record(_))).then_some(rk))
            }
            _ => None,
        }
    }

    fn alt_pattern(&mut self, a: &lf::CaseAlt) -> (String, Option<(String, BTreeMap<String, String>)>) {
        use lf::case_alt::Sum as A;
        match a.sum.as_ref() {
            Some(A::Default(_)) | None => ("_".into(), None),
            Some(A::Variant(v)) => {
                let k = self.key_tc(v.con.as_ref());
                let con = self.p.id(v.variant_interned_str);
                let binder = self.p.id(v.binder_interned_str);
                let body = a.body.as_ref();
                if let (Some(rk), Some(body)) = (self.variant_arg_record(&k, &con), body) {
                    if self.only_projected(body, &binder) {
                        let fs = self.record_fields(&rk).unwrap_or_default();
                        let base = binder.trim_start_matches('$').to_string();
                        let map: BTreeMap<String, String> =
                            fs.iter().map(|f| (f.clone(), id(&format!("{base}_{f}")))).collect();
                        let pat = format!(".{} ⟨{}⟩", id(&con), fs.iter().map(|f| map[f].clone()).collect::<Vec<_>>().join(", "));
                        return (pat, Some((binder, map)));
                    }
                }
                (format!(".{} {}", id(&con), id(&binder)), None)
            }
            Some(A::Enum(e)) => (format!(".{}", id(&self.p.id(e.constructor_interned_str))), None),
            Some(A::BuiltinCon(c)) => (
                match lf::BuiltinCon::try_from(*c) {
                    Ok(lf::BuiltinCon::ConTrue) => "true",
                    Ok(lf::BuiltinCon::ConFalse) => "false",
                    _ => "()",
                }
                .into(),
                None,
            ),
            Some(A::Nil(_)) => ("[]".into(), None),
            Some(A::Cons(c)) => (format!("{} :: {}", self.var(c.var_head_interned_str), self.var(c.var_tail_interned_str)), None),
            Some(A::OptionalNone(_)) => ("none".into(), None),
            Some(A::OptionalSome(s)) => (format!("some {}", self.var(s.var_body_interned_str)), None),
        }
    }

    /// Whether the alternatives cover every value of the scrutinee.
    fn exhaustive(&self, alts: &[lf::CaseAlt]) -> bool {
        use lf::case_alt::Sum as A;
        if alts.iter().any(|a| matches!(a.sum, Some(A::Default(_)) | None)) {
            return true;
        }
        let Some(first) = alts.first().and_then(|a| a.sum.as_ref()) else { return false };
        match first {
            A::Variant(v) => {
                let k = self.key_tc(v.con.as_ref());
                let Some(d) = self.w.data_type(&k) else { return false };
                let Some(lf::def_data_type::DataCons::Variant(vs)) = d.data_cons.as_ref() else { return false };
                let have: BTreeSet<String> = alts
                    .iter()
                    .filter_map(|a| match a.sum.as_ref() {
                        Some(A::Variant(v)) => Some(self.p.id(v.variant_interned_str)),
                        _ => None,
                    })
                    .collect();
                let p = self.w.pkg(&k.0);
                vs.fields.iter().all(|f| have.contains(&p.id(f.field_interned_str)))
            }
            A::Enum(e) => {
                let k = self.key_tc(e.con.as_ref());
                let Some(d) = self.w.data_type(&k) else { return false };
                let Some(lf::def_data_type::DataCons::Enum(en)) = d.data_cons.as_ref() else { return false };
                alts.len() >= en.constructors_interned_str.len()
            }
            A::BuiltinCon(_) => {
                let cs: BTreeSet<i32> = alts.iter().filter_map(|a| match a.sum.as_ref() { Some(A::BuiltinCon(c)) => Some(*c), _ => None }).collect();
                cs.len() >= 2 || cs.contains(&(lf::BuiltinCon::ConUnit as i32))
            }
            A::Nil(_) | A::Cons(_) => {
                alts.iter().any(|a| matches!(a.sum, Some(A::Nil(_)))) && alts.iter().any(|a| matches!(a.sum, Some(A::Cons(_))))
            }
            A::OptionalNone(_) | A::OptionalSome(_) => {
                alts.iter().any(|a| matches!(a.sum, Some(A::OptionalNone(_)))) && alts.iter().any(|a| matches!(a.sum, Some(A::OptionalSome(_))))
            }
            A::Default(_) => true,
        }
    }

    /// A block: an update block (`monadic`), or a `let` block, whose body is an update
    /// when `in_update` (then a binding that may fail fails the update).
    fn block(&mut self, b: &lf::Block, monadic: bool, in_update: bool) -> String {
        let mut out = String::new();
        let mut close = 0;
        let aliases = self.aliases.len();
        for (i, bind) in b.bindings.iter().enumerate() {
            // `let y = x` (damlc's `let wild = xs` before a case): use `x` for `y`, so that
            // Lean sees a match on the parameter itself and the recursion is structural.
            // Only when nothing later in the block binds `x` or `y` again (a later `y`
            // would otherwise be renamed to `x`).
            if !monadic {
                if let (Some(v), Some(be)) = (&bind.binder, &bind.bound) {
                    if let Some(lf::expr::Sum::VarInternedStr(x)) = self.p.expr(be).sum.as_ref() {
                        let x = self.resolve(&self.p.id(*x));
                        let mut rebound = BTreeSet::new();
                        for later in &b.bindings[i + 1..] {
                            if let Some(lv) = &later.binder {
                                rebound.insert(self.p.id(lv.var_interned_str));
                            }
                            if let Some(le) = &later.bound {
                                binders_in(self.p, le, &mut rebound);
                            }
                        }
                        if let Some(body) = &b.body {
                            binders_in(self.p, body, &mut rebound);
                        }
                        let destructured = self.fields.iter().any(|(f, _)| *f == x);
                        let y = self.p.id(v.var_interned_str);
                        if !rebound.contains(&x) && !rebound.contains(&y) && !destructured {
                            self.aliases.push((y, x));
                            continue;
                        }
                    }
                }
            }
            let (name, ty) = match &bind.binder {
                Some(v) => (self.var(v.var_interned_str), v.r#type.as_ref().map(|t| self.ty(t))),
                None => ("_".into(), None),
            };
            let tyann = ty.map(|t| format!(" : {t}")).unwrap_or_default();
            if monadic {
                let bound = bind.bound.as_ref().map(|e| self.update_expr(e)).unwrap_or_default();
                let _ = write!(out, "(ubind {bound} fun ({name}{tyann}) => ");
            } else if in_update && bind.bound.as_ref().is_some_and(|e| self.may_error(e)) {
                // Daml-LF evaluates a `let` strictly: an error in the bound value fails
                // the update.
                let bound = self.lifted(bind.bound.as_ref().unwrap());
                let _ = write!(out, "(ubind {bound} fun ({name}{tyann}) => ");
            } else {
                let bound = bind.bound.as_ref().map(|e| self.expr(e)).unwrap_or_default();
                let _ = write!(out, "(let {name}{tyann} := {bound}; ");
            }
            close += 1;
        }
        match &b.body {
            Some(body) if monadic || in_update => out.push_str(&self.update_expr(body)),
            _ => out.push_str(&self.opt(&b.body)),
        }
        out.push_str(&")".repeat(close));
        self.aliases.truncate(aliases);
        out
    }

    /// The variable an LF variable stands for, through the block aliases in scope.
    fn resolve(&self, v: &str) -> String {
        match self.aliases.iter().rev().find(|(a, _)| a == v) {
            Some((_, x)) => x.clone(),
            None => v.to_string(),
        }
    }

    fn expr(&mut self, e: &lf::Expr) -> String {
        use lf::expr::Sum as S;
        let e = self.p.expr(e);
        if let Some(v) = self.subst.get(&(e as *const lf::Expr)) {
            return v.clone();
        }
        if self.update_at == Some(e as *const lf::Expr) {
            self.update_at = None;
            return self.update_expr(e);
        }
        let Some(sum) = e.sum.as_ref() else { return self.w.unsupported("empty expression") };
        match sum {
            S::VarInternedStr(v) => self.var(*v),
            S::Val(v) => {
                let k = abs(&self.p.value_ref(v), &self.p.id);
                let cut = self.w.cut.borrow().clone();
                if let Some((dicts, comp)) = cut {
                    if dicts.contains(&k) {
                        return self.w.cut_dict(&k, &comp);
                    }
                }
                self.w.name('v', &k)
            }
            S::Builtin(b) => self.builtin(*b),
            S::BuiltinCon(c) => match lf::BuiltinCon::try_from(*c) {
                Ok(lf::BuiltinCon::ConTrue) => "true".into(),
                Ok(lf::BuiltinCon::ConFalse) => "false".into(),
                _ => "()".into(),
            },
            S::BuiltinLit(l) => self.lit(l),
            S::RecCon(r) => {
                let c = r.tycon.as_ref().unwrap();
                let ty = {
                    let head = self.w.name('t', &self.key_tc(c.tycon.as_ref()));
                    if c.args.is_empty() { head } else { format!("({} {})", head, c.args.iter().map(|a| self.ty(a)).collect::<Vec<_>>().join(" ")) }
                };
                let fs: Vec<String> = r
                    .fields
                    .iter()
                    .map(|f| format!("{} := {}", id(&self.p.id(f.field_interned_str)), f.expr.as_ref().map(|x| self.expr(x)).unwrap_or_default()))
                    .collect();
                format!("({{ {} }} : {})", fs.join(", "), ty)
            }
            S::RecProj(r) => {
                let field = self.p.id(r.field_interned_str);
                if let Some(S::VarInternedStr(x)) = r.record.as_deref().map(|x| self.p.expr(x)).and_then(|x| x.sum.as_ref()) {
                    let x = self.resolve(&self.p.id(*x));
                    if let Some((_, m)) = self.fields.iter().rev().find(|(v, _)| *v == x) {
                        if let Some(n) = m.get(&field) {
                            return n.clone();
                        }
                    }
                }
                let c = r.tycon.as_ref().unwrap();
                let tn = self.w.name('t', &self.key_tc(c.tycon.as_ref()));
                format!("({}.{} {})", tn, id(&field), self.opt(&r.record))
            }
            S::RecUpd(r) => {
                let rec = self.opt(&r.record);
                let upd = self.opt(&r.update);
                format!("{{ {} with {} := {} }}", rec, id(&self.p.id(r.field_interned_str)), upd)
            }
            S::VariantCon(v) => {
                let c = v.tycon.as_ref().unwrap();
                let tn = self.w.name('t', &self.key_tc(c.tycon.as_ref()));
                let args: Vec<String> = c.args.iter().map(|a| self.ty(a)).collect();
                format!("(@{}.{} {} {})", tn, id(&self.p.id(v.variant_con_interned_str)), args.join(" "), self.opt(&v.variant_arg))
            }
            S::EnumCon(c) => {
                let tn = self.w.name('t', &self.key_tc(c.tycon.as_ref()));
                format!("{}.{}", tn, id(&self.p.id(c.enum_con_interned_str)))
            }
            S::StructCon(s) => {
                let fs: Vec<String> = s
                    .fields
                    .iter()
                    .filter(|f| self.w.projected.contains(&self.p.id(f.field_interned_str)))
                    .map(|f| {
                        let n = self.p.id(f.field_interned_str);
                        format!("{} := {}", id(&n), f.expr.as_ref().map(|x| self.expr(x)).unwrap_or_default())
                    })
                    .collect();
                format!("{{ {} }}", fs.join(", "))
            }
            S::StructProj(s) => format!("({}).{}", self.opt(&s.r#struct), id(&self.p.id(s.field_interned_str))),
            S::StructUpd(s) => {
                let st = self.opt(&s.r#struct);
                let up = self.opt(&s.update);
                format!("{{ {} with {} := {} }}", st, id(&self.p.id(s.field_interned_str)), up)
            }
            S::App(a) => {
                // A builtin the prelude lacks: the whole application is opaque.
                if let Some(S::Builtin(b)) = self.p.app_spine(e).0.sum.as_ref() {
                    if let Some(n) = missing_builtin(*b) {
                        return self.unsupported(&format!("builtin {n}"), e);
                    }
                }
                let f = self.opt(&a.fun);
                let args: Vec<String> = a.args.iter().map(|x| self.expr(x)).collect();
                format!("({} {})", f, args.join(" "))
            }
            S::TyApp(a) => {
                let tys: Vec<String> = a.types.iter().map(|t| self.ty(t)).collect();
                // Daml orders contract ids by their bytes, which the model does not know:
                // an order on a type that holds one is opaque, not the order of creation.
                if let Some(S::Builtin(b)) = a.expr.as_deref().map(|x| self.p.expr(x)).and_then(|x| x.sum.as_ref()) {
                    use lf::BuiltinFunction as B;
                    let ord = [B::Less, B::LessEq, B::Greater, B::GreaterEq].iter().find(|o| **o as i32 == *b);
                    if let Some(o) = ord {
                        if tys.iter().any(|t| t.contains("LF.ContractId")) {
                            return format!("(LF.{}_OPAQUE {})", o.as_str_name(), tys.join(" "));
                        }
                    }
                }
                let f = self.opt(&a.expr);
                format!("({} {})", f, tys.join(" "))
            }
            S::Abs(a) => {
                let ps: Vec<String> = a
                    .param
                    .iter()
                    .map(|p| format!("({} : {})", self.var(p.var_interned_str), p.r#type.as_ref().map(|t| self.ty(t)).unwrap_or("_".into())))
                    .collect();
                format!("(fun {} => {})", ps.join(" "), self.opt(&a.body))
            }
            S::TyAbs(a) => {
                let ps: Vec<String> = a.param.iter().map(|p| self.tvar(p)).collect();
                format!("(fun {} => {})", ps.join(" "), self.opt(&a.body))
            }
            // A case or `let` whose value is visibly an update is translated as one.
            S::Case(_) if self.update_shaped(e) => self.update_expr(e),
            S::Case(c) => self.case(c, Mode::Pure),
            S::Let(b) => {
                let in_update = b.body.as_deref().is_some_and(|x| self.update_shaped(x));
                self.block(b, false, in_update)
            }
            S::Nil(n) => format!("([] : List {})", n.r#type.as_ref().map(|t| self.ty(t)).unwrap_or("_".into())),
            S::Cons(c) => {
                let mut parts: Vec<String> = c.front.iter().map(|x| self.expr(x)).collect();
                parts.push(self.opt(&c.tail));
                format!("({})", parts.join(" :: "))
            }
            S::OptionalNone(n) => format!("(none : Option {})", n.r#type.as_ref().map(|t| self.ty(t)).unwrap_or("_".into())),
            S::OptionalSome(s) => format!("(some {})", self.opt(&s.value)),
            S::Update(u) => self.update(e, u),
            S::Throw(t) => {
                let rt = t.return_type.as_ref().map(|t| self.ty(t)).unwrap_or("_".into());
                if self.in_precond && rt == "Bool" {
                    // A throw in a template's `ensure` fails the create, as `false` does.
                    "false".into()
                } else {
                    format!("(LF.Abort.abort : {rt})")
                }
            }
            S::ToAny(_) => self.unsupported("to_any", e),
            S::FromAny(_) => self.unsupported("from_any", e),
            S::TypeRep(_) => self.unsupported("type_rep", e),
            S::ToAnyException(_) | S::FromAnyException(_) => self.unsupported("exceptions as values", e),
            S::ToInterface(_) | S::FromInterface(_) | S::CallInterface(_) | S::SignatoryInterface(_) | S::ObserverInterface(_)
            | S::ViewInterface(_) | S::UnsafeFromInterface(_) | S::InterfaceTemplateTypeRep(_) | S::ToRequiredInterface(_)
            | S::FromRequiredInterface(_) | S::UnsafeFromRequiredInterface(_) => self.unsupported("interfaces", e),
            S::ChoiceController(_) | S::ChoiceObserver(_) => self.unsupported("choice controller as a value", e),
            S::Experimental(_) => self.unsupported("experimental builtin", e),
            S::InternedExpr(_) => unreachable!(),
        }
    }

    /// A case, with its alternatives translated by `mode`.
    fn case(&mut self, c: &lf::Case, mode: Mode) -> String {
        {
                let scrut = self.opt(&c.scrut);
                // A case on a Bool is written as `bif`, which proofs can split on.
                {
                    use lf::case_alt::Sum as A;
                    let mut t = None;
                    let mut f = None;
                    let mut d = None;
                    let mut other = false;
                    for a in &c.alts {
                        let body = a.body.as_ref();
                        match a.sum.as_ref() {
                            Some(A::BuiltinCon(x)) if *x == lf::BuiltinCon::ConTrue as i32 => t = t.or(body),
                            Some(A::BuiltinCon(x)) if *x == lf::BuiltinCon::ConFalse as i32 => f = f.or(body),
                            Some(A::Default(_)) => d = d.or(body),
                            _ => other = true,
                        }
                    }
                    if !other && (t.is_some() || f.is_some()) {
                        let t = t.or(d).map(|b| self.in_mode(b, mode)).unwrap_or("LF.Abort.abort".into());
                        let f = f.or(d).map(|b| self.in_mode(b, mode)).unwrap_or("LF.Abort.abort".into());
                        return format!("(bif {scrut} then {t} else {f})");
                    }
                }
                let mut alts = Vec::new();
                for a in &c.alts {
                    let (pat, bind) = self.alt_pattern(a);
                    let pushed = bind.is_some();
                    if let Some(b) = bind {
                        self.fields.push(b);
                    }
                    let body = a.body.as_ref().map(|b| self.in_mode(b, mode)).unwrap_or_default();
                    if pushed {
                        self.fields.pop();
                    }
                    alts.push(format!("| {pat} => {body}"));
                }
                if !self.exhaustive(&c.alts) {
                    alts.push("| _ => LF.Abort.abort".into());
                }
                format!("(match {} with {})", scrut, alts.join(" "))
            }
    }

    fn in_mode(&mut self, e: &lf::Expr, mode: Mode) -> String {
        match mode {
            Mode::Pure => self.expr(e),
            Mode::Lifted => self.lifted(e),
            Mode::Update => self.update_expr(e),
        }
    }

    /// Can evaluating `e` (an `error` or `throw` in it, outside any lambda, update or
    /// call) fail? A call's own errors are not seen: see the book's limits.
    fn may_error(&self, e: &lf::Expr) -> bool {
        use lf::expr::Sum as S;
        let e = self.p.expr(e);
        match e.sum.as_ref() {
            Some(S::Abs(_)) | Some(S::TyAbs(_)) | Some(S::Update(_)) => false,
            Some(S::Throw(_)) => true,
            Some(S::App(_)) if self.is_error_app(e) => true,
            // A top-level value that is not a function is evaluated where it is used
            // (damlc floats `error "…"` out into one).
            Some(S::Val(v)) => self.w.caf_may_error(&abs(&self.p.value_ref(v), &self.p.id)),
            _ => self.p.children(e).iter().any(|c| self.may_error(c)),
        }
    }

    /// Is `e` visibly of an update type: an update, or a `let` or `case` with one as its
    /// body or as one of its alternatives (all of which then have its type)?
    fn update_shaped(&self, e: &lf::Expr) -> bool {
        use lf::expr::Sum as S;
        let e = self.p.expr(e);
        match e.sum.as_ref() {
            Some(S::Update(_)) => true,
            Some(S::Let(b)) => b.body.as_deref().is_some_and(|x| self.update_shaped(x)),
            Some(S::Case(c)) => c.alts.iter().any(|a| a.body.as_ref().is_some_and(|x| self.update_shaped(x))),
            _ => false,
        }
    }

    /// Is `e` an application of the `ERROR` builtin, or of a standard library function
    /// that only raises an error (`error`, and the failures damlc writes for a pattern
    /// match)? A library function is matched by module and name, and its body must
    /// raise the error, so that a DAR's own `GHC.Err:error` that returns is not one.
    fn is_error_app(&self, e: &lf::Expr) -> bool {
        use lf::expr::Sum as S;
        match self.p.app_spine(e).0.sum.as_ref() {
            Some(S::Builtin(b)) => *b == lf::BuiltinFunction::Error as i32,
            Some(S::Val(v)) => self.w.always_errors(&abs(&self.p.value_ref(v), &self.p.id), 4),
            _ => false,
        }
    }

    /// The direct parts of `e` Daml-LF evaluates before `e` itself, when `e` is not a
    /// `let` or a `case` (whose bodies are translated in place).
    fn strict_parts<'x>(&self, e: &'x lf::Expr) -> Vec<&'x lf::Expr>
    where
        'a: 'x,
    {
        use lf::expr::Sum as S;
        let p: &'x LoadedPackage = self.p;
        match e.sum.as_ref() {
            Some(S::Abs(_)) | Some(S::TyAbs(_)) | Some(S::Let(_)) => vec![],
            Some(S::Case(c)) => c.scrut.as_deref().into_iter().collect(),
            _ => p.children(e),
        }
    }

    /// Bind each strict part of `e` that may fail with `ubind` first, so that its error
    /// fails the update, then write `inner` with those parts replaced by their variables.
    fn strict_bind(&mut self, e: &lf::Expr, inner: impl FnOnce(&mut Self) -> String) -> String {
        let e = self.p.expr(e);
        let parts: Vec<&lf::Expr> = self.strict_parts(e).into_iter().map(|c| self.p.expr(c)).filter(|c| self.may_error(c)).collect();
        let mut out = String::new();
        let mut keys = Vec::new();
        for c in &parts {
            let lifted = self.lifted(c);
            self.fresh += 1;
            let v = format!("«err{}»", self.fresh);
            let _ = write!(out, "(ubind {lifted} fun {v} => ");
            self.subst.insert(*c as *const lf::Expr, v);
            keys.push(*c as *const lf::Expr);
        }
        out.push_str(&inner(self));
        for k in keys {
            self.subst.remove(&k);
        }
        out.push_str(&")".repeat(parts.len()));
        out
    }

    /// A pure expression as an update that returns its value, or fails where Daml-LF's
    /// evaluation of it would.
    fn lifted(&mut self, e: &lf::Expr) -> String {
        use lf::expr::Sum as S;
        let e = self.p.expr(e);
        if !self.may_error(e) {
            return format!("(upure {})", self.expr(e));
        }
        match e.sum.as_ref() {
            Some(S::Val(v)) => {
                // The value's own body, lifted in place.
                let k = abs(&self.p.value_ref(v), &self.p.id);
                let body = self.w.value(&k).and_then(|d| d.expr.as_ref()).unwrap();
                let mut t = Tr::new(self.w, &k.0);
                t.lifted(body)
            }
            Some(S::Throw(_)) => "(LF.ufail \"throw\")".into(),
            Some(S::App(_)) if self.is_error_app(e) => "(LF.ufail \"error\")".into(),
            Some(S::Let(b)) => {
                // Every binding lifted in turn, then the body.
                let mut out = String::new();
                for bind in &b.bindings {
                    let (name, ty) = match &bind.binder {
                        Some(v) => (self.var(v.var_interned_str), v.r#type.as_ref().map(|t| self.ty(t))),
                        None => ("_".into(), None),
                    };
                    let tyann = ty.map(|t| format!(" : {t}")).unwrap_or_default();
                    let bound = bind.bound.as_ref().map(|x| self.lifted(x)).unwrap_or_default();
                    let _ = write!(out, "(ubind {bound} fun ({name}{tyann}) => ");
                }
                out.push_str(&b.body.as_ref().map(|x| self.lifted(x)).unwrap_or_default());
                out.push_str(&")".repeat(b.bindings.len()));
                out
            }
            Some(S::Case(c)) => self.strict_bind(e, |t| t.case(c, Mode::Lifted)),
            _ => self.strict_bind(e, |t| format!("(upure {})", t.expr(e))),
        }
    }

    /// An expression of an update type: a `let` or `case` around updates keeps their
    /// pure parts' errors as failures of the update.
    fn update_expr(&mut self, e: &lf::Expr) -> String {
        use lf::expr::Sum as S;
        let e = self.p.expr(e);
        match e.sum.as_ref() {
            Some(S::Let(b)) => self.block(b, false, true),
            Some(S::Case(c)) => self.strict_bind(e, |t| t.case(c, Mode::Update)),
            Some(S::Update(_)) => self.expr(e),
            _ if self.may_error(e) => self.strict_bind(e, |t| t.expr(e)),
            _ => self.expr(e),
        }
    }

    fn update(&mut self, e: &lf::Expr, u: &lf::Update) -> String {
        use lf::update::Sum as U;
        match u.sum.as_ref() {
            Some(U::Pure(p)) => format!("(upure {})", self.opt(&p.expr)),
            Some(U::Block(b)) => self.block(b, true, true),
            Some(U::Create(c)) => {
                let k = self.key_tc(c.template.as_ref());
                format!("({} {})", self.w.name('c', &k), self.opt(&c.expr))
            }
            Some(U::Exercise(x)) => {
                let k = self.key_tc(x.template.as_ref());
                let ch = self.p.id(x.choice_interned_str);
                format!("({} {} {})", self.w.exercise_name(&k, &ch), self.opt(&x.cid), self.opt(&x.arg))
            }
            Some(U::Fetch(f)) => {
                let k = self.key_tc(f.template.as_ref());
                format!("({} {})", self.w.name('f', &k), self.opt(&f.cid))
            }
            Some(U::EmbedExpr(x)) => self.opt(&x.body),
            Some(U::GetTime(_)) => "ugetTime".into(),
            Some(U::TryCatch(_)) => self.unsupported("try/catch", e),
            Some(U::LedgerTimeLt(_)) => self.unsupported("ledger time", e),
            Some(U::ExerciseByKey(_)) | Some(U::FetchByKey(_)) | Some(U::QueryNByKey(_)) => self.unsupported("contract keys", e),
            Some(_) => self.unsupported("interface updates", e),
            None => self.w.unsupported("empty update"),
        }
    }
}

const PRELUDE: &str = include_str!("plain_lean_prelude.lean");

/// The builtin functions the prelude defines: every `def` or `opaque` whose name is in
/// capitals.
fn prelude_builtins() -> &'static BTreeSet<String> {
    static B: std::sync::OnceLock<BTreeSet<String>> = std::sync::OnceLock::new();
    B.get_or_init(|| {
        PRELUDE
            .lines()
            .filter_map(|l| l.strip_prefix("def ").or_else(|| l.strip_prefix("opaque ")))
            .filter_map(|l| l.split_whitespace().next())
            .filter(|n| n.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_'))
            .map(str::to_string)
            .collect()
    })
}

thread_local! {
    /// Builtins a test pretends the prelude lacks.
    static HIDDEN: std::cell::RefCell<BTreeSet<String>> = Default::default();
}

/// The name of builtin `b` when the prelude does not define it.
fn missing_builtin(b: i32) -> Option<String> {
    let n = lf::BuiltinFunction::try_from(b).map(|b| b.as_str_name().to_string()).unwrap_or_else(|_| format!("#{b}"));
    let hidden = HIDDEN.with(|h| h.borrow().contains(&n));
    (hidden || !prelude_builtins().contains(&n)).then_some(n)
}

/// Every expression variable some binder inside `e` binds, by its LF name.
fn binders_in(p: &LoadedPackage, e: &lf::Expr, out: &mut BTreeSet<String>) {
    use lf::expr::Sum as S;
    use lf::update::Sum as U;
    let x = p.expr(e);
    let block = |b: &lf::Block, out: &mut BTreeSet<String>| {
        for bind in &b.bindings {
            if let Some(v) = &bind.binder {
                out.insert(p.id(v.var_interned_str));
            }
        }
    };
    match x.sum.as_ref() {
        Some(S::Abs(a)) => out.extend(a.param.iter().map(|v| p.id(v.var_interned_str))),
        Some(S::Let(b)) => block(b, out),
        Some(S::Update(u)) => match u.sum.as_ref() {
            Some(U::Block(b)) => block(b, out),
            Some(U::TryCatch(t)) => {
                out.insert(p.id(t.var_interned_str));
            }
            _ => {}
        },
        Some(S::Case(c)) => {
            for a in &c.alts {
                use lf::case_alt::Sum as A;
                match a.sum.as_ref() {
                    Some(A::Variant(v)) => {
                        out.insert(p.id(v.binder_interned_str));
                    }
                    Some(A::Cons(c)) => {
                        out.insert(p.id(c.var_head_interned_str));
                        out.insert(p.id(c.var_tail_interned_str));
                    }
                    Some(A::OptionalSome(o)) => {
                        out.insert(p.id(o.var_body_interned_str));
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    for c in p.children(x) {
        binders_in(p, c, out);
    }
}

/// The free expression variables of `e`, by their LF names.
fn free_vars(p: &LoadedPackage, e: &lf::Expr, out: &mut BTreeSet<String>) {
    use lf::expr::Sum as S;
    use lf::update::Sum as U;
    let x = p.expr(e);
    // Variables bound by a block's bindings are free in neither later bindings nor the body.
    let block = |b: &lf::Block, out: &mut BTreeSet<String>| {
        let mut bound: BTreeSet<String> = BTreeSet::new();
        for bind in &b.bindings {
            if let Some(be) = &bind.bound {
                let mut inner = BTreeSet::new();
                free_vars(p, be, &mut inner);
                out.extend(inner.difference(&bound).cloned());
            }
            if let Some(v) = &bind.binder {
                bound.insert(p.id(v.var_interned_str));
            }
        }
        if let Some(body) = &b.body {
            let mut inner = BTreeSet::new();
            free_vars(p, body, &mut inner);
            out.extend(inner.difference(&bound).cloned());
        }
    };
    let without = |e: &lf::Expr, bound: &[String], out: &mut BTreeSet<String>| {
        let mut inner = BTreeSet::new();
        free_vars(p, e, &mut inner);
        out.extend(inner.into_iter().filter(|v| !bound.contains(v)));
    };
    match x.sum.as_ref() {
        Some(S::VarInternedStr(v)) => {
            out.insert(p.id(*v));
        }
        Some(S::Abs(a)) => {
            let bound: Vec<String> = a.param.iter().map(|v| p.id(v.var_interned_str)).collect();
            if let Some(b) = &a.body {
                without(b, &bound, out);
            }
        }
        Some(S::Let(b)) => block(b, out),
        Some(S::Update(u)) if matches!(u.sum, Some(U::Block(_))) => {
            let Some(U::Block(b)) = &u.sum else { unreachable!() };
            block(b, out)
        }
        Some(S::Update(u)) if matches!(u.sum, Some(U::TryCatch(_))) => {
            let Some(U::TryCatch(t)) = &u.sum else { unreachable!() };
            if let Some(te) = &t.try_expr {
                free_vars(p, te, out);
            }
            if let Some(c) = &t.catch_expr {
                without(c, &[p.id(t.var_interned_str)], out);
            }
        }
        Some(S::Case(c)) => {
            if let Some(s) = &c.scrut {
                free_vars(p, s, out);
            }
            for a in &c.alts {
                use lf::case_alt::Sum as A;
                let bound: Vec<String> = match a.sum.as_ref() {
                    Some(A::Variant(v)) => vec![p.id(v.binder_interned_str)],
                    Some(A::Cons(c)) => vec![p.id(c.var_head_interned_str), p.id(c.var_tail_interned_str)],
                    Some(A::OptionalSome(o)) => vec![p.id(o.var_body_interned_str)],
                    _ => vec![],
                };
                if let Some(b) = &a.body {
                    without(b, &bound, out);
                }
            }
        }
        _ => {
            for c in p.children(x) {
                free_vars(p, c, out);
            }
        }
    }
}

/// Every reference (type, synonym, value, template operation) inside an expression or type.
/// Reached references of an expression. The payload of a `throw` is not reached (the
/// translation drops it), nor a dictionary field that no reached code projects.
fn refs_expr(p: &LoadedPackage, e: &lf::Expr, out: &mut BTreeSet<Node>, proj: &BTreeSet<String>, seen: &mut BTreeSet<String>) {
    use lf::expr::Sum as S;
    let x = p.expr(e);
    match x.sum.as_ref() {
        Some(S::Throw(t)) => {
            t.return_type.iter().for_each(|t| refs_ty(p, t, out));
            return;
        }
        Some(S::StructCon(sc)) => {
            for f in &sc.fields {
                if proj.contains(&p.id(f.field_interned_str)) {
                    if let Some(fe) = &f.expr {
                        refs_expr(p, fe, out, proj, seen);
                    }
                }
            }
            return;
        }
        Some(S::StructProj(sp)) => {
            seen.insert(p.id(sp.field_interned_str));
        }
        _ => {}
    }
    for c in p.children(x) {
        refs_expr(p, c, out, proj, seen);
    }
    refs_node(p, x, out);
}

fn refs_node(p: &LoadedPackage, x: &lf::Expr, out: &mut BTreeSet<Node>) {
    use lf::expr::Sum as S;
    {
        let k = |t: Option<&lf::TypeConId>| abs(&p.tycon(t), &p.id);
        match x.sum.as_ref() {
            Some(S::Val(v)) => {
                out.insert(Node::Val(abs(&p.value_ref(v), &p.id)));
            }
            Some(S::RecCon(r)) => {
                if let Some(c) = &r.tycon {
                    out.insert(Node::Ty(k(c.tycon.as_ref())));
                    c.args.iter().for_each(|t| refs_ty(p, t, out));
                }
            }
            Some(S::RecProj(r)) => {
                if let Some(c) = &r.tycon {
                    out.insert(Node::Ty(k(c.tycon.as_ref())));
                }
            }
            Some(S::VariantCon(v)) => {
                if let Some(c) = &v.tycon {
                    out.insert(Node::Ty(k(c.tycon.as_ref())));
                    c.args.iter().for_each(|t| refs_ty(p, t, out));
                }
            }
            Some(S::EnumCon(c)) => {
                out.insert(Node::Ty(k(c.tycon.as_ref())));
            }
            Some(S::TyApp(a)) => a.types.iter().for_each(|t| refs_ty(p, t, out)),
            Some(S::Abs(a)) => a.param.iter().filter_map(|v| v.r#type.as_ref()).for_each(|t| refs_ty(p, t, out)),
            Some(S::Let(b)) => b.bindings.iter().filter_map(|v| v.binder.as_ref()?.r#type.as_ref()).for_each(|t| refs_ty(p, t, out)),
            Some(S::Nil(n)) => n.r#type.iter().for_each(|t| refs_ty(p, t, out)),
            Some(S::Cons(n)) => n.r#type.iter().for_each(|t| refs_ty(p, t, out)),
            Some(S::OptionalNone(n)) => n.r#type.iter().for_each(|t| refs_ty(p, t, out)),
            Some(S::Throw(t)) => t.return_type.iter().for_each(|t| refs_ty(p, t, out)),
            Some(S::Update(u)) => {
                use lf::update::Sum as U;
                match u.sum.as_ref() {
                    Some(U::Create(c)) => {
                        out.insert(Node::Create(k(c.template.as_ref())));
                    }
                    Some(U::Fetch(f)) => {
                        out.insert(Node::Fetch(k(f.template.as_ref())));
                    }
                    Some(U::Exercise(x)) => {
                        out.insert(Node::Exercise(k(x.template.as_ref()), p.id(x.choice_interned_str)));
                    }
                    Some(U::Block(b)) => b.bindings.iter().filter_map(|v| v.binder.as_ref()?.r#type.as_ref()).for_each(|t| refs_ty(p, t, out)),
                    _ => {}
                }
            }
            Some(S::Case(c)) => {
                for a in &c.alts {
                    if let Some(lf::case_alt::Sum::Variant(v)) = &a.sum {
                        out.insert(Node::Ty(k(v.con.as_ref())));
                    }
                }
            }
            _ => {}
        }
    }
}

fn refs_ty(p: &LoadedPackage, t: &lf::Type, out: &mut BTreeSet<Node>) {
    use lf::r#type::Sum as T;
    let t = p.ty(t);
    match t.sum.as_ref() {
        Some(T::Var(v)) => v.args.iter().for_each(|a| refs_ty(p, a, out)),
        Some(T::Con(c)) => {
            out.insert(Node::Ty(abs(&p.tycon(c.tycon.as_ref()), &p.id)));
            c.args.iter().for_each(|a| refs_ty(p, a, out));
        }
        Some(T::Syn(s)) => {
            let sid = s.tysyn.as_ref().unwrap();
            out.insert(Node::Syn(abs(&p.qname(sid.module.as_ref(), sid.name_interned_dname), &p.id)));
            s.args.iter().for_each(|a| refs_ty(p, a, out));
        }
        Some(T::Builtin(b)) => {
            if b.builtin == lf::BuiltinType::Update as i32 {
                out.insert(Node::Ledger);
            }
            b.args.iter().for_each(|a| refs_ty(p, a, out));
        }
        Some(T::Forall(f)) => f.body.iter().for_each(|b| refs_ty(p, b, out)),
        Some(T::Struct(s)) => s.fields.iter().filter_map(|f| f.r#type.as_ref()).for_each(|t| refs_ty(p, t, out)),
        Some(T::Tapp(a)) => {
            a.lhs.iter().for_each(|x| refs_ty(p, x, out));
            a.rhs.iter().for_each(|x| refs_ty(p, x, out));
        }
        _ => {}
    }
}

impl<'a> World<'a> {
    fn deps(&self, n: &Node) -> BTreeSet<Node> {
        let mut out = BTreeSet::new();
        match n {
            Node::Ty(k) => {
                let p = self.pkg(&k.0);
                if let Some(d) = self.data_type(k) {
                    use lf::def_data_type::DataCons as DC;
                    match d.data_cons.as_ref() {
                        Some(DC::Record(r)) | Some(DC::Variant(r)) => {
                            r.fields.iter().filter_map(|f| f.r#type.as_ref()).for_each(|t| refs_ty(p, t, &mut out))
                        }
                        _ => {}
                    }
                }
            }
            Node::Syn(k) => {
                let p = self.pkg(&k.0);
                if let Some(s) = self.synonym(k) {
                    s.r#type.iter().for_each(|t| refs_ty(p, t, &mut out));
                }
            }
            Node::Val(k) => {
                let p = self.pkg(&k.0);
                if let Some(v) = self.value(k) {
                    if let Some(t) = v.name_with_type.as_ref().and_then(|n| n.r#type.as_ref()) {
                        refs_ty(p, t, &mut out);
                    }
                    if let Some(e) = &v.expr {
                        refs_expr(p, e, &mut out, &self.projected, &mut self.seen_proj.borrow_mut());
                    }
                }
            }
            Node::Precond(k) => {
                let p = self.pkg(&k.0);
                out.insert(Node::Ty(k.clone()));
                if let Some(e) = self.template(k).and_then(|t| t.precond.as_ref()) {
                    refs_expr(p, e, &mut out, &self.projected, &mut self.seen_proj.borrow_mut());
                }
            }
            Node::Create(k) => {
                out.insert(Node::Precond(k.clone()));
                out.insert(Node::Ledger);
            }
            Node::Fetch(k) => {
                out.insert(Node::Ty(k.clone()));
                out.insert(Node::Ledger);
            }
            Node::Exercise(k, c) => {
                let p = self.pkg(&k.0);
                out.insert(Node::Fetch(k.clone()));
                if let Some(ch) = self.template(k).and_then(|t| t.choices.iter().find(|x| p.id(x.name_interned_str) == *c)) {
                    if let Some(a) = ch.arg_binder.as_ref().and_then(|a| a.r#type.as_ref()) {
                        refs_ty(p, a, &mut out);
                    }
                    if let Some(r) = &ch.ret_type {
                        refs_ty(p, r, &mut out);
                    }
                    if let Some(e) = &ch.update {
                        refs_expr(p, e, &mut out, &self.projected, &mut self.seen_proj.borrow_mut());
                    }
                }
            }
            Node::Ledger => {
                for t in &self.templates {
                    out.insert(Node::Ty(t.clone()));
                }
            }
        }
        out
    }

    fn is_type(n: &Node) -> bool {
        matches!(n, Node::Ty(_) | Node::Syn(_) | Node::Ledger)
    }
}

/// Tarjan's strongly connected components, in dependency order (leaves first).
fn sccs(nodes: &BTreeSet<Node>, deps: &BTreeMap<Node, BTreeSet<Node>>) -> Vec<Vec<Node>> {
    struct St<'x> {
        deps: &'x BTreeMap<Node, BTreeSet<Node>>,
        nodes: &'x BTreeSet<Node>,
        index: HashMap<Node, usize>,
        low: HashMap<Node, usize>,
        on: BTreeSet<Node>,
        stack: Vec<Node>,
        next: usize,
        out: Vec<Vec<Node>>,
    }
    fn go(s: &mut St, v: &Node) {
        s.index.insert(v.clone(), s.next);
        s.low.insert(v.clone(), s.next);
        s.next += 1;
        s.stack.push(v.clone());
        s.on.insert(v.clone());
        let ds: Vec<Node> = s.deps.get(v).map(|d| d.iter().filter(|x| s.nodes.contains(*x)).cloned().collect()).unwrap_or_default();
        for w in ds {
            if !s.index.contains_key(&w) {
                go(s, &w);
                let lw = s.low[&w];
                let lv = s.low[v];
                s.low.insert(v.clone(), lv.min(lw));
            } else if s.on.contains(&w) {
                let iw = s.index[&w];
                let lv = s.low[v];
                s.low.insert(v.clone(), lv.min(iw));
            }
        }
        if s.low[v] == s.index[v] {
            let mut comp = Vec::new();
            loop {
                let w = s.stack.pop().unwrap();
                s.on.remove(&w);
                comp.push(w.clone());
                if &w == v {
                    break;
                }
            }
            comp.reverse();
            s.out.push(comp);
        }
    }
    let mut s = St { deps, nodes, index: HashMap::new(), low: HashMap::new(), on: BTreeSet::new(), stack: Vec::new(), next: 0, out: Vec::new() };
    for n in nodes {
        if !s.index.contains_key(n) {
            go(&mut s, n);
        }
    }
    s.out
}

/// What a translation reached and what it could not translate.
#[derive(Debug, Default)]
pub struct Report {
    /// Definitions reached from the main package's templates.
    pub reached: usize,
    /// Of those, the ones from the main package, plus the template operations.
    pub main: usize,
    /// Lean declarations written, by kind.
    pub emitted: BTreeMap<String, usize>,
    /// Builtin functions the translation used.
    pub builtins: BTreeSet<String>,
    /// Constructs written as `LF.unsupported`, by kind, with how often.
    pub unsupported: BTreeMap<String, usize>,
}

/// Translate a DAR into one Lean file: the prelude, then every type and value reached
/// from the main package's templates, then the ledger and the template operations.
pub fn translate(path: &std::path::Path) -> Result<(String, Report)> {
    translate_hiding(path, &[])
}

/// `translate`, with the prelude's builtins `hidden` treated as missing (for tests of the
/// missing-builtin path).
pub fn translate_hiding(path: &std::path::Path, hidden: &[&str]) -> Result<(String, Report)> {
    // The translation recurses through daml-stdlib's expressions; give it a big stack.
    let path = path.to_path_buf();
    let hidden: BTreeSet<String> = hidden.iter().map(|s| s.to_string()).collect();
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || {
            HIDDEN.with(|h| *h.borrow_mut() = hidden);
            translate_here(&path)
        })?
        .join()
        .map_err(|_| anyhow::anyhow!("the translation panicked"))?
}

fn translate_here(path: &std::path::Path) -> Result<(String, Report)> {
    let dar = read_dar(path)?;
    let mut loaded = Vec::new();
    for (name, bytes) in &dar.dalfs {
        loaded.push(load_dalf(name, bytes)?);
    }
    let main_src = dar.main_dalf().context("no main dalf")?;
    let main_id = loaded.iter().find(|p| p.source == main_src).context("main")?.id.clone();
    let mut w = World {
        pkgs: loaded.iter().map(|p| (p.id.clone(), p)).collect(),
        names: Default::default(),
        taken: Default::default(),
        main: main_id.clone(),
        templates: Vec::new(),
        builtins: Default::default(),
        unsupported: Default::default(),
        structs: Default::default(),
        projected: BTreeSet::new(),
        seen_proj: Default::default(),
        syn_src: Default::default(),
        used_syns: Default::default(),
        cut: Default::default(),
        cur_syns: Default::default(),
        anon_structs: Default::default(),
        caf_errors: Default::default(),
        missing: Default::default(),
        sites: Default::default(),
    };
    let mp = w.pkg(&main_id);
    for m in &mp.pkg.modules {
        let mname = mp.dname(m.name_interned_dname);
        for t in &m.templates {
            w.templates.push((main_id.clone(), mname.clone(), mp.dname(t.tycon_interned_dname)));
        }
    }
    // Reach everything from the main package's templates, until the set of projected
    // dictionary fields is stable.
    let (nodes, deps) = loop {
        let (nodes, deps) = reach(&w);
        let seen = w.seen_proj.borrow().clone();
        if !seen.is_subset(&w.projected) {
            w.projected.extend(seen);
            w.seen_proj.borrow_mut().clear();
            continue;
        }
        // A dry run of the emission finds the synonyms that anonymous struct types name.
        let before = w.used_syns.borrow().len();
        let mut scratch = String::new();
        let mut st = BTreeMap::new();
        let mut deps = deps;
        for n in &nodes {
            w.cur_syns.borrow_mut().clear();
            emit_type(&w, n, &mut scratch, &mut st);
            emit_value(&w, n, &mut scratch, &mut st);
            let extra: Vec<Node> = w.cur_syns.borrow().iter().map(|k| Node::Syn(k.clone())).filter(|x| x != n).collect();
            deps.entry(n.clone()).or_default().extend(extra);
        }
        if w.used_syns.borrow().len() == before {
            break (nodes, deps);
        }
    };
    w.unsupported.borrow_mut().clear();
    *w.sites.borrow_mut() = 0;
    let types: BTreeSet<Node> = nodes.iter().filter(|n| World::is_type(n)).cloned().collect();
    let values: BTreeSet<Node> = nodes.iter().filter(|n| !World::is_type(n)).cloned().collect();
    let mut out = String::new();
    out.push_str(PRELUDE);
    out.push_str(&emit_anon_structs(&w.anon_structs.borrow()));
    // Types.
    let mut stats: BTreeMap<String, usize> = BTreeMap::new();
    for comp in sccs(&types, &deps) {
        let mutual = comp.len() > 1 || comp.iter().any(|n| deps.get(n).is_some_and(|d| d.contains(n)));
        if mutual {
            out.push_str("mutual\n");
        }
        for n in &comp {
            emit_type(&w, n, &mut out, &mut stats);
        }
        if mutual {
            out.push_str("end\n");
        }
        emit_inhabited(&w, &comp, &mut out);
        out.push('\n');
    }
    // Values and template operations.
    for comp in sccs(&values, &deps) {
        let recursive = comp.len() > 1 || deps.get(&comp[0]).is_some_and(|d| d.contains(&comp[0]));
        if !recursive {
            emit_value(&w, &comp[0], &mut out, &mut stats);
            out.push('\n');
            continue;
        }
        // A recursive component: its dictionaries are written out in place, cut, so that
        // only the functions stay mutually recursive.
        let keys: BTreeSet<Key> = comp.iter().filter_map(|n| if let Node::Val(k) = n { Some(k.clone()) } else { None }).collect();
        let dicts: BTreeSet<Key> = keys.iter().filter(|k| w.is_dict(k)).cloned().collect();
        *w.cut.borrow_mut() = Some((dicts.clone(), keys.clone()));
        let rest: Vec<&Node> = comp.iter().filter(|n| !matches!(n, Node::Val(k) if dicts.contains(k))).collect();
        if rest.len() > 1 {
            out.push_str("mutual\n");
        }
        // Recursion Lean can prove terminating stays a `def`; any other becomes a
        // `partial def`, an opaque constant without its equations.
        // The cut dictionaries are written in place, without their methods that lead back
        // into the component, so only calls between the other members recurse.
        let members: BTreeSet<Key> = keys.difference(&dicts).cloned().collect();
        let kw = if structural(&w, &members, &rest) {
            "def"
        } else {
            *stats.entry("partial (no termination proof)".into()).or_default() += rest.len();
            "partial def"
        };
        for n in &rest {
            emit_value_kw(&w, n, &mut out, &mut stats, kw);
        }
        if rest.len() > 1 {
            out.push_str("end\n");
        }
        *w.cut.borrow_mut() = None;
        for n in &comp {
            if matches!(n, Node::Val(k) if dicts.contains(k)) {
                emit_value(&w, n, &mut out, &mut stats);
            }
        }
        out.push('\n');
    }
    let main_pkg_nodes = nodes.iter().filter(|n| match n {
        Node::Ty(k) | Node::Syn(k) | Node::Val(k) => k.0 == w.main,
        _ => true,
    }).count();
    let report = Report {
        reached: nodes.len(),
        main: main_pkg_nodes,
        emitted: stats,
        builtins: w.builtins.borrow().clone(),
        unsupported: w.unsupported.borrow().clone(),
    };
    if let Some(k) = w.missing.borrow().first() {
        anyhow::bail!("the DAR references {}:{}, which none of its packages defines", k.1, k.2);
    }
    Ok((out, report))
}

fn emit_type(w: &World, n: &Node, out: &mut String, stats: &mut BTreeMap<String, usize>) {
    use lf::def_data_type::DataCons as DC;
    match n {
        Node::Ledger => {
            *stats.entry("ledger".into()).or_default() += 1;
            out.push_str("inductive Contract where\n");
            for t in &w.templates {
                let _ = writeln!(out, "  | {} (c : {})", id(&t.2), w.name('t', t));
            }
            out.push_str("\nabbrev Ledger := LF.Ledger Contract\nabbrev Update := LF.Update Contract\n");
            out.push_str("instance {α : Type} : Inhabited (Update α) := ⟨LF.ufail \"abort\"⟩\n");
            out.push_str("@[reducible] def upure {α : Type} : α → Update α := LF.upure\n");
            out.push_str("@[reducible] def ubind {α β : Type} : Update α → (α → Update β) → Update β := LF.ubind\n");
            out.push_str("def ugetTime : Update LF.Timestamp := LF.ugetTime\n");
        }
        Node::Ty(k) => {
            let Some(d) = w.data_type(k) else {
                let _ = writeln!(out, "-- missing data type {k:?}");
                return;
            };
            let tr = Tr::new(w, &k.0);
            let p = tr.p;
            let params: Vec<String> = d.params.iter().map(|v| tr.tparam(v)).collect();
            let name = w.name('t', k);
            let ps = params.join(" ");
            match d.data_cons.as_ref() {
                Some(DC::Record(r)) => {
                    *stats.entry("record".into()).or_default() += 1;
                    let _ = writeln!(out, "structure {name} {ps} where");
                    if r.fields.is_empty() {
                        out.push_str("  mk ::\n");
                    }
                    for f in &r.fields {
                        let _ = writeln!(out, "  {} : {}", id(&p.id(f.field_interned_str)), f.r#type.as_ref().map(|t| tr.ty(t)).unwrap_or_default());
                    }
                }
                Some(DC::Variant(v)) if v.fields.is_empty() => {
                    // An empty type (such as `Erased`): every type a binder takes must
                    // carry an abort value, so it gets values that no Daml code makes.
                    *stats.entry("empty variant (opaque)".into()).or_default() += 1;
                    let _ = writeln!(out, "structure {name} {ps} where\n  opaque_val : Nat");
                }
                Some(DC::Variant(v)) => {
                    *stats.entry("variant".into()).or_default() += 1;
                    let _ = writeln!(out, "inductive {name} {ps} where");
                    for f in &v.fields {
                        let _ = writeln!(out, "  | {} (arg : {})", id(&p.id(f.field_interned_str)), f.r#type.as_ref().map(|t| tr.ty(t)).unwrap_or_default());
                    }
                }
                Some(DC::Enum(e)) => {
                    *stats.entry("enum".into()).or_default() += 1;
                    let _ = writeln!(out, "inductive {name} {ps} where");
                    for c in &e.constructors_interned_str {
                        let _ = writeln!(out, "  | {}", id(&p.id(*c)));
                    }
                }
                _ => {
                    // An interface: opaque values, with more than one of them.
                    *stats.entry("interface (opaque)".into()).or_default() += 1;
                    let _ = writeln!(out, "structure {name} {ps} where\n  opaque_val : Nat");
                }
            }
        }
        Node::Syn(k) => {
            let Some(s) = w.synonym(k) else {
                let _ = writeln!(out, "-- missing synonym {k:?}");
                return;
            };
            let tr = Tr::new(w, &k.0);
            let p = tr.p;
            let params: Vec<String> = s.params.iter().map(|v| tr.tparam(v)).collect();
            let name = w.name('s', k);
            let t = s.r#type.as_ref().map(|t| p.ty(t));
            match t.and_then(|t| t.sum.as_ref()) {
                Some(lf::r#type::Sum::Struct(st)) => {
                    *stats.entry("type class (structure)".into()).or_default() += 1;
                    // Parameters carry their abort instances, so that every field has a default:
                    // a dictionary literal leaves out the methods no reached code uses.
                    let params: Vec<String> = s.params.iter().map(|v| tr.tvar(v)).collect();
                    let _ = writeln!(out, "structure {name} {} where", params.join(" "));
                    if st.fields.is_empty() {
                        out.push_str("  mk ::\n");
                    }
                    for f in &st.fields {
                        let ft = f.r#type.as_ref().map(|t| tr.tt(t)).unwrap_or(TT::C("Unit".into(), vec![]));
                        let _ = writeln!(out, "  {} : {} := {}", id(&p.id(f.field_interned_str)), render(&ft), abort_term(&ft));
                    }
                    let binders: Vec<String> = s
                        .params
                        .iter()
                        .map(|v| {
                            let n = id(&p.id(v.var_interned_str));
                            let k = v.kind.as_ref().map(|k| tr.kind(k)).unwrap_or("Type".into());
                            match abort_inst(&n, &k) {
                                Some(i) => format!("{{{n} : {k}}} {i}"),
                                None => format!("{{{n} : {k}}}"),
                            }
                        })
                        .collect();
                    let args: Vec<String> = s.params.iter().map(|v| id(&p.id(v.var_interned_str))).collect();
                    let head = if args.is_empty() { name.clone() } else { format!("({} {})", name, args.join(" ")) };
                    let _ = writeln!(out, "instance {} : LF.Abort {} := LF.Abort.hiding {{}}", binders.join(" "), head);
                }
                _ => {
                    *stats.entry("synonym".into()).or_default() += 1;
                    let _ = writeln!(out, "abbrev {name} {} := {}", params.join(" "), t.map(|t| tr.ty(t)).unwrap_or_default());
                }
            }
        }
        _ => {}
    }
}

/// The type of a value, `forall`s included.
fn value_sig(tr: &Tr, t: &lf::Type) -> String {
    tr.ty(t)
}

fn emit_value(w: &World, n: &Node, out: &mut String, stats: &mut BTreeMap<String, usize>) {
    emit_value_kw(w, n, out, stats, "def")
}

/// `emit_value` with `kw` as the keyword of each definition (`partial def` for a
/// recursive component whose termination Lean is not expected to prove).
fn emit_value_kw(w: &World, n: &Node, out: &mut String, stats: &mut BTreeMap<String, usize>, kw: &str) {
    match n {
        Node::Val(k) => {
            let Some(v) = w.value(k) else {
                w.missing.borrow_mut().insert(k.clone());
                return;
            };
            let mut tr = Tr::new(w, &k.0);
            let ty = v.name_with_type.as_ref().and_then(|n| n.r#type.as_ref()).map(|t| value_sig(&tr, t)).unwrap_or("_".into());
            // A function whose result is an update, under all its parameters: its body is
            // translated as an update, so that a pure error in it fails the update.
            if let (Some(t), Some(e)) = (v.name_with_type.as_ref().and_then(|n| n.r#type.as_ref()), v.expr.as_ref()) {
                let mut t = tr.tt(t);
                let mut arrows = 0;
                let t = loop {
                    t = match t {
                        TT::Forall(_, b) => *b,
                        TT::Arrow(_, b) => {
                            arrows += 1;
                            *b
                        }
                        t => break t,
                    };
                };
                let mut b = tr.p.expr(e);
                let mut params = 0;
                loop {
                    match b.sum.as_ref() {
                        Some(lf::expr::Sum::TyAbs(a)) if a.body.is_some() => b = tr.p.expr(a.body.as_deref().unwrap()),
                        Some(lf::expr::Sum::Abs(a)) if a.body.is_some() => {
                            params += a.param.len();
                            b = tr.p.expr(a.body.as_deref().unwrap());
                        }
                        // damlc puts `let`s between the parameters of a choice's body.
                        Some(lf::expr::Sum::Let(l)) if params < arrows && l.body.is_some() => b = tr.p.expr(l.body.as_deref().unwrap()),
                        _ => break,
                    }
                }
                if params == arrows && matches!(&t, TT::C(h, _) if h == "Update") {
                    tr.update_at = Some(b as *const lf::Expr);
                }
            }
            let body = v.expr.as_ref().map(|e| tr.expr(e)).unwrap_or_default();
            *stats.entry(if k.0 == w.main { "main package value" } else { "library value" }.into()).or_default() += 1;
            let _ = writeln!(out, "{kw} {} : {} :=\n  {}", w.name('v', k), ty, body);
        }
        Node::Precond(k) => {
            let t = w.template(k).unwrap();
            let mut tr = Tr::new(w, &k.0);
            tr.in_precond = true;
            let this = tr.var(t.param_interned_str);
            let body = t.precond.as_ref().map(|e| tr.expr(e)).unwrap_or("true".into());
            let _ = writeln!(out, "{kw} {} ({this} : {}) : Bool :=\n  {}", w.name('p', k), w.name('t', k), body);
        }
        Node::Create(k) => {
            let tn = w.name('t', k);
            let _ = writeln!(
                out,
                "{kw} {} (c : {tn}) : Update (LF.ContractId {tn}) :=\n  LF.ucreate {} Contract.{} c",
                w.name('c', k),
                w.name('p', k),
                id(&k.2)
            );
        }
        Node::Fetch(k) => {
            let tn = w.name('t', k);
            let _ = writeln!(
                out,
                "{kw} {} (cid : LF.ContractId {tn}) : Update {tn} :=\n  ubind (LF.ulookup cid) fun o => match o with\n    | some (Contract.{} c) => upure c\n    | _ => LF.ufail \"fetch\"",
                w.name('f', k),
                id(&k.2)
            );
        }
        Node::Exercise(k, c) => {
            let t = w.template(k).unwrap();
            let mut tr = Tr::new(w, &k.0);
            let p = tr.p;
            let ch = t.choices.iter().find(|x| p.id(x.name_interned_str) == *c).unwrap();
            let tn = w.name('t', k);
            let this = tr.var(t.param_interned_str);
            let selfb = tr.var(ch.self_binder_interned_str);
            let (argn, argt) = match &ch.arg_binder {
                Some(a) => (tr.var(a.var_interned_str), a.r#type.as_ref().map(|t| tr.ty(t)).unwrap_or_default()),
                None => ("_arg".into(), "Unit".into()),
            };
            let ret = ch.ret_type.as_ref().map(|t| tr.ty(t)).unwrap_or("Unit".into());
            let body = ch.update.as_ref().map(|e| tr.update_expr(e)).unwrap_or_default();
            *stats.entry("choice".into()).or_default() += 1;
            let _ = writeln!(
                out,
                "{kw} {} ({selfb} : LF.ContractId {tn}) ({this} : {tn}) ({argn} : {argt}) : Update {ret} :=\n  {body}",
                w.body_name(k, c)
            );
            let archive = if ch.consuming { "LF.uarchive cid" } else { "upure ()" };
            let _ = writeln!(
                out,
                "{kw} {} (cid : LF.ContractId {tn}) (arg : {argt}) : Update {ret} :=\n  ubind ({} cid) fun this => ubind ({archive}) fun _ => {} cid this arg",
                w.exercise_name(k, c),
                w.name('f', k),
                w.body_name(k, c)
            );
        }
        _ => {}
    }
}

/// How a variable relates to a function's parameters, for the termination guess.
#[derive(Clone, Copy, PartialEq)]
enum Size {
    /// The parameter itself (or an alias of it).
    Param(usize),
    /// A strict part of the parameter: bound by a case on it.
    Smaller(usize),
}

/// One recursive call: callee, and for each argument the parameter it is strictly
/// smaller than, if any.
struct Call {
    callee: Key,
    args: Vec<Option<usize>>,
}

/// Does Lean's structural recursion accept the recursive component `rest` (its values
/// are `keys`)? A guess: every member is a value, every use of a member is a call with
/// all its parameters, and some choice of one parameter per member makes every call pass,
/// at the callee's parameter, a variable a case took apart from the caller's.
fn structural(w: &World, keys: &BTreeSet<Key>, rest: &[&Node]) -> bool {
    let mut params: BTreeMap<Key, usize> = BTreeMap::new();
    let mut calls: BTreeMap<Key, Vec<Call>> = BTreeMap::new();
    for n in rest {
        let Node::Val(k) = n else { return false };
        let Some(e) = w.value(k).and_then(|v| v.expr.as_ref()) else { return false };
        let p = w.pkg(&k.0);
        let mut env: HashMap<String, Size> = HashMap::new();
        let mut cur = p.expr(e);
        let mut np = 0;
        loop {
            match cur.sum.as_ref() {
                Some(lf::expr::Sum::TyAbs(a)) if a.body.is_some() => cur = p.expr(a.body.as_deref().unwrap()),
                Some(lf::expr::Sum::Abs(a)) if a.body.is_some() => {
                    for v in &a.param {
                        env.insert(p.id(v.var_interned_str), Size::Param(np));
                        np += 1;
                    }
                    cur = p.expr(a.body.as_deref().unwrap());
                }
                _ => break,
            }
        }
        params.insert(k.clone(), np);
        let mut cs = Vec::new();
        if !rec_calls(p, cur, keys, &env, &mut cs) {
            return false;
        }
        calls.insert(k.clone(), cs);
    }
    if calls.values().all(|c| c.is_empty()) {
        return true;
    }
    // Every call passes at least the callee's parameters.
    if calls.values().flatten().any(|c| c.args.len() < params.get(&c.callee).copied().unwrap_or(usize::MAX)) {
        return false;
    }
    // Search a parameter per member (few members, few parameters).
    let members: Vec<&Key> = params.keys().collect();
    let total: usize = members.iter().map(|k| params[*k].max(1)).product();
    if members.iter().any(|k| params[*k] == 0) || total > 256 {
        return false;
    }
    let mut choice = vec![0usize; members.len()];
    loop {
        let pick: BTreeMap<&Key, usize> = members.iter().copied().zip(choice.iter().copied()).collect();
        let ok = members.iter().all(|caller| {
            calls[*caller].iter().all(|c| c.args.get(pick[&c.callee]).copied().flatten() == Some(pick[caller]))
        });
        if ok {
            return true;
        }
        // Next choice.
        let mut i = 0;
        loop {
            if i == members.len() {
                return false;
            }
            choice[i] += 1;
            if choice[i] < params[members[i]] {
                break;
            }
            choice[i] = 0;
            i += 1;
        }
    }
}

/// The calls to `keys` inside `e`; false if a member is used other than as a call's head.
fn rec_calls(p: &LoadedPackage, e: &lf::Expr, keys: &BTreeSet<Key>, env: &HashMap<String, Size>, out: &mut Vec<Call>) -> bool {
    use lf::expr::Sum as S;
    let x = p.expr(e);
    let size_of = |a: &lf::Expr, env: &HashMap<String, Size>| -> Option<usize> {
        let a = p.expr(a);
        let v = match a.sum.as_ref() {
            Some(S::VarInternedStr(v)) => p.id(*v),
            // A field of a part is a part (a record a variant constructor carries).
            Some(S::RecProj(r)) => match r.record.as_deref().map(|r| p.expr(r).sum.as_ref()) {
                Some(Some(S::VarInternedStr(v))) => p.id(*v),
                _ => return None,
            },
            _ => return None,
        };
        match env.get(&v) {
            Some(Size::Smaller(i)) => Some(*i),
            _ => None,
        }
    };
    let shadow = |env: &HashMap<String, Size>, names: &[String]| {
        let mut env = env.clone();
        for n in names {
            env.remove(n);
        }
        env
    };
    match x.sum.as_ref() {
        Some(S::Val(v)) => {
            let k = abs(&p.value_ref(v), &p.id);
            !keys.contains(&k)
        }
        Some(S::App(_)) => {
            let (head, args) = p.app_spine(x);
            if let Some(S::Val(v)) = head.sum.as_ref() {
                let k = abs(&p.value_ref(v), &p.id);
                if keys.contains(&k) {
                    out.push(Call { callee: k, args: args.iter().map(|a| size_of(a, env)).collect() });
                    return args.iter().all(|a| rec_calls(p, a, keys, env, out));
                }
            }
            p.children(x).iter().all(|c| rec_calls(p, c, keys, env, out))
        }
        Some(S::Abs(a)) => {
            let names: Vec<String> = a.param.iter().map(|v| p.id(v.var_interned_str)).collect();
            let env = shadow(env, &names);
            a.body.as_deref().is_none_or(|b| rec_calls(p, b, keys, &env, out))
        }
        Some(S::Let(b)) => {
            let mut env = env.clone();
            for bind in &b.bindings {
                if let Some(be) = &bind.bound {
                    if !rec_calls(p, be, keys, &env, out) {
                        return false;
                    }
                }
                if let Some(v) = &bind.binder {
                    let name = p.id(v.var_interned_str);
                    // `let y = x` keeps x's size; `let y = x.f` of a part is a part.
                    let alias = bind.bound.as_ref().and_then(|be| match p.expr(be).sum.as_ref() {
                        Some(S::VarInternedStr(x)) => env.get(&p.id(*x)).copied(),
                        _ => size_of(be, &env).map(Size::Smaller),
                    });
                    match alias {
                        Some(s) => env.insert(name, s),
                        None => env.remove(&name),
                    };
                }
            }
            b.body.as_deref().is_none_or(|b| rec_calls(p, b, keys, &env, out))
        }
        Some(S::Case(c)) => {
            let scrut = c.scrut.as_deref().map(|s| p.expr(s));
            if let Some(s) = c.scrut.as_deref() {
                if !rec_calls(p, s, keys, env, out) {
                    return false;
                }
            }
            let part = match scrut.and_then(|s| s.sum.as_ref()) {
                Some(S::VarInternedStr(v)) => match env.get(&p.id(*v)) {
                    Some(Size::Param(i)) | Some(Size::Smaller(i)) => Some(*i),
                    None => None,
                },
                _ => None,
            };
            c.alts.iter().all(|a| {
                use lf::case_alt::Sum as A;
                let names: Vec<String> = match a.sum.as_ref() {
                    Some(A::Variant(v)) => vec![p.id(v.binder_interned_str)],
                    Some(A::Cons(c)) => vec![p.id(c.var_head_interned_str), p.id(c.var_tail_interned_str)],
                    Some(A::OptionalSome(o)) => vec![p.id(o.var_body_interned_str)],
                    _ => vec![],
                };
                let mut env = shadow(env, &names);
                if let Some(i) = part {
                    for n in names {
                        env.insert(n, Size::Smaller(i));
                    }
                }
                a.body.as_ref().is_none_or(|b| rec_calls(p, b, keys, &env, out))
            })
        }
        _ => {
            // Update blocks and other binders: their variables shadow, and have no size.
            let mut names = BTreeSet::new();
            binders_in(p, x, &mut names);
            let names: Vec<String> = names.into_iter().collect();
            let env = shadow(env, &names);
            p.children(x).iter().all(|c| rec_calls(p, c, keys, &env, out))
        }
    }
}

/// `LF.Abort` instances for the data types of one component, each built from a
/// constructor whose fields already have one. Type parameters carry `LF.Abort` too, never
/// `Inhabited`, so that every type's instance is found the same way everywhere.
fn emit_inhabited(w: &World, comp: &[Node], out: &mut String) {
    use lf::def_data_type::DataCons as DC;
    let keys: BTreeSet<Key> = comp.iter().filter_map(|n| if let Node::Ty(k) = n { Some(k.clone()) } else { None }).collect();
    let mut done: BTreeSet<Key> = BTreeSet::new();
    let pending_in = |p: &LoadedPackage, t: &lf::Type, done: &BTreeSet<Key>| {
        let mut r = BTreeSet::new();
        refs_ty(p, t, &mut r);
        r.iter().any(|n| matches!(n, Node::Ty(k) if keys.contains(k) && !done.contains(k)))
    };
    loop {
        let mut progress = false;
        for k in &keys {
            if done.contains(k) {
                continue;
            }
            let Some(d) = w.data_type(k) else { done.insert(k.clone()); continue };
            let tr = Tr::new(w, &k.0);
            let p = tr.p;
            let name = w.name('t', k);
            let value = match d.data_cons.as_ref() {
                Some(DC::Record(r)) => {
                    if r.fields.iter().any(|f| f.r#type.as_ref().is_some_and(|t| pending_in(p, t, &done))) {
                        None
                    } else {
                        let fs: Vec<String> = r.fields.iter().map(|f| format!("{} := LF.Abort.abort", id(&p.id(f.field_interned_str)))).collect();
                        Some(format!("{{ {} }}", fs.join(", ")))
                    }
                }
                Some(DC::Variant(v)) if v.fields.is_empty() => Some("{ opaque_val := 0 }".to_string()),
                Some(DC::Variant(v)) => v
                    .fields
                    .iter()
                    .find(|f| !f.r#type.as_ref().is_some_and(|t| pending_in(p, t, &done)))
                    .map(|f| format!("{}.{} LF.Abort.abort", name, id(&p.id(f.field_interned_str)))),
                Some(DC::Enum(e)) => e.constructors_interned_str.first().map(|c| format!("{}.{}", name, id(&p.id(*c)))),
                _ => Some("{ opaque_val := 0 }".to_string()),
            };
            let Some(value) = value else { continue };
            let mut binders = Vec::new();
            let mut args = Vec::new();
            for v in &d.params {
                let n = id(&p.id(v.var_interned_str));
                let kd = v.kind.as_ref().map(|x| tr.kind(x)).unwrap_or("Type".into());
                match kd.as_str() {
                    "Type" => binders.push(format!("{{{n} : Type}} [LF.Abort {n}]")),
                    "(Type → Type)" => binders.push(format!("{{{n} : Type → Type}} [∀ x, LF.Abort ({n} x)]")),
                    _ => binders.push(format!("{{{n} : {kd}}}")),
                }
                args.push(n);
            }
            let head = if args.is_empty() { name.clone() } else { format!("({} {})", name, args.join(" ")) };
            let _ = writeln!(out, "instance {} : LF.Abort {} := LF.Abort.hiding ({})", binders.join(" "), head, value);
            done.insert(k.clone());
            progress = true;
        }
        if !progress {
            break;
        }
    }
}

fn reach(w: &World) -> (BTreeSet<Node>, BTreeMap<Node, BTreeSet<Node>>) {
    let mp = w.pkg(&w.main);
    let mut nodes: BTreeSet<Node> = BTreeSet::new();
    let mut todo: Vec<Node> = vec![Node::Ledger];
    todo.extend(w.used_syns.borrow().iter().map(|k| Node::Syn(k.clone())));
    for t in &w.templates {
        todo.push(Node::Create(t.clone()));
        let tp = w.template(t).unwrap();
        for c in &tp.choices {
            todo.push(Node::Exercise(t.clone(), mp.id(c.name_interned_str)));
        }
    }
    let mut deps: BTreeMap<Node, BTreeSet<Node>> = BTreeMap::new();
    while let Some(n) = todo.pop() {
        if !nodes.insert(n.clone()) {
            continue;
        }
        let d = w.deps(&n);
        for x in &d {
            if !nodes.contains(x) {
                todo.push(x.clone());
            }
        }
        deps.insert(n, d);
    }
    (nodes, deps)
}

#[cfg(test)]
mod tests {
    use super::id;

    /// A Daml variable named like a name the translation writes is renamed, not only
    /// quoted: Lean reads `«true»` as `true`, so `fun («true» : Bool) => true` would
    /// return its argument.
    #[test]
    fn written_names_are_renamed() {
        for n in super::WRITTEN_NAMES {
            assert_eq!(id(n), format!("«{n}'»"));
        }
        assert_eq!(id("match"), "«match»");
        assert_eq!(id("owner"), "owner");
    }
}
