//! Static security checks over decoded Daml-LF 2 packages.
//!
//! Everything here works on the compiled program only. Source code and
//! comments in the DAR are never consulted, so the same checks run on a
//! package fetched from a ledger (`PackageService.GetPackage`) where no
//! source is available.

use crate::archive::LoadedPackage;
use crate::ctx::QName;
use crate::proto::daml_lf_2::{self as lf, BuiltinFunction as BF};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub enum Severity {
    Critical,
    High,
    Medium,
    Low,
    Info,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Finding {
    pub rule: &'static str,
    pub severity: Severity,
    /// `Module:Template` or `Module:Template/Choice`, or a package.
    pub subject: String,
    /// `module path:line` of the definition, from the location info that
    /// damlc embeds in the .dalf.
    pub location: Option<String>,
    pub message: String,
}

/// What a choice body can do on the ledger, collected transitively through
/// every value definition it calls (in any package of the DAR).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
pub enum Effect {
    Create(String),
    CreateInterface(String),
    Exercise(String, String),
    ExerciseInterface(String, String),
    ExerciseByKey(String, String),
    Fetch(String),
    FetchInterface(String),
    FetchByKey(String),
    LookupByKey(String),
    GetTime,
    Builtin(String),
}

impl std::fmt::Display for Effect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Effect::Create(t) => write!(f, "create {t}"),
            Effect::CreateInterface(t) => write!(f, "create (via interface) {t}"),
            Effect::Exercise(t, c) => write!(f, "exercise {t}/{c}"),
            Effect::ExerciseInterface(t, c) => write!(f, "exercise (interface) {t}/{c}"),
            Effect::ExerciseByKey(t, c) => write!(f, "exercise by key {t}/{c}"),
            Effect::Fetch(t) => write!(f, "fetch {t}"),
            Effect::FetchInterface(t) => write!(f, "fetch (interface) {t}"),
            Effect::FetchByKey(t) => write!(f, "fetch by key {t}"),
            Effect::LookupByKey(t) => write!(f, "lookup by key {t}"),
            Effect::GetTime => write!(f, "getTime"),
            Effect::Builtin(b) => write!(f, "builtin {b}"),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ChoiceSummary {
    pub template: String,
    pub choice: String,
    pub consuming: bool,
    pub location: Option<String>,
    pub controllers: String,
    /// Effect -> "direct" or the name of the first helper value it came through.
    pub effects: BTreeMap<String, String>,
}

type VKey = (String, String, String);

pub struct World<'a> {
    pub pkgs: Vec<&'a LoadedPackage>,
    by_id: HashMap<&'a str, &'a LoadedPackage>,
    values: HashMap<VKey, (&'a LoadedPackage, &'a lf::DefValue)>,
    main_id: String,
}

/// Builtins worth reporting when reachable from a choice.
fn interesting_builtin(b: BF) -> Option<(Severity, &'static str)> {
    Some(match b {
        BF::TextToParty => (
            Severity::Medium,
            "parties constructed from free text (partyFromText)",
        ),
        BF::CoerceContractId => (
            Severity::Low,
            "contract id type coerced (coerceContractId); the template type is not checked",
        ),
        BF::ExternalCall | BF::ExternalCallLegacyDev => (
            Severity::High,
            "calls an external service from inside a transaction",
        ),
        BF::Trace => (Severity::Low, "debug/trace output left in production code"),
        _ => return None,
    })
}

impl<'a> World<'a> {
    pub fn new(pkgs: &'a [LoadedPackage], main_id: &str) -> Self {
        let mut by_id = HashMap::new();
        let mut values = HashMap::new();
        for p in pkgs {
            by_id.insert(p.id.as_str(), p);
            for m in &p.pkg.modules {
                let mname = p.dname(m.name_interned_dname);
                for v in &m.values {
                    if let Some(nt) = &v.name_with_type {
                        values.insert(
                            (p.id.clone(), mname.clone(), p.dname(nt.name_interned_dname)),
                            (p, v),
                        );
                    }
                }
            }
        }
        World {
            pkgs: pkgs.iter().collect(),
            by_id,
            values,
            main_id: main_id.to_string(),
        }
    }

    /// The package with this id, if the DAR (or a `--with` DAR) has it.
    pub fn package(&self, id: &str) -> Option<&'a LoadedPackage> {
        self.by_id.get(id).copied()
    }

    /// Human-readable absolute name: `Module:Name` inside the main package,
    /// `package-name:Module:Name` elsewhere.
    pub fn display(&self, p: &LoadedPackage, q: &QName) -> String {
        let (pid, m, n) = q.absolute(&p.id);
        if pid == self.main_id {
            format!("{m}:{n}")
        } else {
            let pname = self
                .by_id
                .get(pid.as_str())
                .map(|p| p.name())
                .unwrap_or_else(|| pid[..8.min(pid.len())].to_string());
            format!("{pname}:{m}:{n}")
        }
    }

    pub fn location(
        &self,
        p: &LoadedPackage,
        module: &str,
        l: Option<&lf::Location>,
    ) -> Option<String> {
        let l = l?;
        let r = l.range.as_ref()?;
        let m = match &l.module {
            Some(m) => p.dname(m.module_name_interned_dname),
            None => module.to_string(),
        };
        // Daml-LF line numbers are 0-based.
        Some(format!("{}.daml:{}", m.replace('.', "/"), r.start_line + 1))
    }

    /// Effects reachable from `e`, following value references transitively.
    pub fn effects(&self, p: &'a LoadedPackage, e: &'a lf::Expr) -> BTreeMap<Effect, String> {
        let mut out = BTreeMap::new();
        let mut visited: HashSet<VKey> = HashSet::new();
        let mut stack: Vec<(&'a LoadedPackage, &'a lf::Expr, Option<String>)> = vec![(p, e, None)];
        while let Some((p, e, via)) = stack.pop() {
            let mut calls: Vec<VKey> = Vec::new();
            p.walk_expr(e, &mut |x| {
                use lf::expr::Sum as S;
                use lf::update::Sum as U;
                let mut add = |eff: Effect| {
                    out.entry(eff)
                        .or_insert_with(|| via.clone().unwrap_or_else(|| "direct".into()));
                };
                match x.sum.as_ref() {
                    Some(S::Val(v)) => calls.push(p.value_ref(v).absolute(&p.id)),
                    Some(S::Builtin(b)) => {
                        if let Ok(bf) = BF::try_from(*b) {
                            if interesting_builtin(bf).is_some() {
                                add(Effect::Builtin(bf.as_str_name().to_string()))
                            }
                        }
                    }
                    Some(S::Update(u)) => {
                        let tc = |t: &Option<lf::TypeConId>| self.display(p, &p.tycon(t.as_ref()));
                        match u.sum.as_ref() {
                            Some(U::Create(c)) => add(Effect::Create(tc(&c.template))),
                            Some(U::CreateInterface(c)) => {
                                add(Effect::CreateInterface(tc(&c.interface)))
                            }
                            Some(U::Exercise(c)) => add(Effect::Exercise(
                                tc(&c.template),
                                p.id(c.choice_interned_str),
                            )),
                            Some(U::ExerciseInterface(c)) => add(Effect::ExerciseInterface(
                                tc(&c.interface),
                                p.id(c.choice_interned_str),
                            )),
                            Some(U::ExerciseByKey(c)) => add(Effect::ExerciseByKey(
                                tc(&c.template),
                                p.id(c.choice_interned_str),
                            )),
                            Some(U::Fetch(c)) => add(Effect::Fetch(tc(&c.template))),
                            Some(U::FetchInterface(c)) => {
                                add(Effect::FetchInterface(tc(&c.interface)))
                            }
                            Some(U::FetchByKey(c)) => add(Effect::FetchByKey(tc(&c.template))),
                            Some(U::QueryNByKey(c)) => add(Effect::LookupByKey(tc(&c.template))),
                            Some(U::GetTime(_)) => add(Effect::GetTime),
                            _ => {}
                        }
                    }
                    _ => {}
                }
            });
            for key in calls {
                if !visited.insert(key.clone()) {
                    continue;
                }
                if let Some((vp, v)) = self.values.get(&key) {
                    if let Some(body) = &v.expr {
                        // Compiler-generated helpers ($$sc_..., $f..., $c...) are
                        // part of the choice itself, not a call worth naming.
                        let via = via.clone().or_else(|| {
                            if key.2.starts_with('$') {
                                return None;
                            }
                            let pname = if key.0 == self.main_id {
                                String::new()
                            } else {
                                format!("{}:", vp.name())
                            };
                            Some(format!("via {pname}{}:{}", key.1, key.2))
                        });
                        stack.push((vp, body, via));
                    }
                }
            }
        }
        out
    }

    pub fn value(
        &self,
        p: &LoadedPackage,
        v: &lf::ValueId,
    ) -> Option<(&'a LoadedPackage, &'a lf::DefValue)> {
        self.values.get(&p.value_ref(v).absolute(&p.id)).copied()
    }

    /// Does `e` depend on variable `var`? Follows calls into other value
    /// definitions: damlc lifts controllers, signatories and choice bodies
    /// into top-level values (`$$sc_T_3 this arg`), so a plain syntactic
    /// search would see `arg` passed to every one of them.
    pub fn depends_on(&self, p: &'a LoadedPackage, e: &'a lf::Expr, var: &str, depth: u32) -> bool {
        use lf::expr::Sum as S;
        let r = p.expr(e);
        match r.sum.as_ref() {
            Some(S::VarInternedStr(v)) => p.id(*v) == var,
            Some(S::App(_)) | Some(S::TyApp(_)) => {
                let (head, args) = p.app_spine(r);
                // Which parameter names does each argument bind to?
                type Callee<'b> = (
                    &'b LoadedPackage,
                    Vec<String>,
                    &'b lf::Expr,
                    Vec<&'b lf::Expr>,
                );
                let callee: Option<Callee<'a>> = match head.sum.as_ref() {
                    Some(S::Val(v)) if depth > 0 => self.value(p, v).and_then(|(vp, dv)| {
                        let (params, body, lets) = vp.lambdas_with_lets(dv.expr.as_ref()?);
                        Some((vp, params, body, lets))
                    }),
                    Some(S::Abs(_)) => {
                        let (params, body, lets) = p.lambdas_with_lets(head);
                        Some((p, params, body, lets))
                    }
                    _ => None,
                };
                match callee {
                    Some((cp, params, body, lets)) => args.iter().enumerate().any(|(i, a)| {
                        if !self.depends_on(p, a, var, depth) {
                            return false;
                        }
                        match params.get(i) {
                            // argument flows into parameter i: does the callee use it?
                            Some(param) => {
                                let d = depth.saturating_sub(1);
                                self.depends_on(cp, body, param, d)
                                    || lets.iter().any(|l| self.depends_on(cp, l, param, d))
                            }
                            None => true,
                        }
                    }),
                    None => {
                        self.depends_on(p, head, var, depth)
                            || args.iter().any(|a| self.depends_on(p, a, var, depth))
                    }
                }
            }
            _ => p
                .children(r)
                .into_iter()
                .any(|c| self.depends_on(p, c, var, depth)),
        }
    }

    /// Is `e` statically the constant `True`? Sees through lifted helper
    /// values and the `case $censure this of true -> true; false -> throw`
    /// wrapper damlc generates around every `ensure`.
    pub fn is_const_true(&self, p: &'a LoadedPackage, e: &'a lf::Expr, depth: u32) -> bool {
        use lf::expr::Sum as S;
        if depth == 0 {
            return false;
        }
        let r = p.expr(e);
        match r.sum.as_ref() {
            Some(S::BuiltinCon(c)) => *c == lf::BuiltinCon::ConTrue as i32,
            Some(S::Case(c)) => {
                let Some(scrut) = c.scrut.as_deref() else {
                    return false;
                };
                self.is_const_true(p, scrut, depth - 1)
                    && c.alts.iter().any(|a| {
                        matches!(a.sum, Some(lf::case_alt::Sum::BuiltinCon(b)) if b == lf::BuiltinCon::ConTrue as i32)
                            && a.body.as_ref().map(|b| self.is_const_true(p, b, depth - 1)).unwrap_or(false)
                    })
            }
            Some(S::Let(b)) => b
                .body
                .as_deref()
                .map(|x| self.is_const_true(p, x, depth - 1))
                .unwrap_or(false),
            Some(S::Abs(_)) | Some(S::TyAbs(_)) => {
                let (_, body) = p.lambdas(r);
                self.is_const_true(p, body, depth - 1)
            }
            Some(S::App(_)) | Some(S::TyApp(_)) | Some(S::Val(_)) => {
                let (head, _) = p.app_spine(r);
                match head.sum.as_ref() {
                    Some(S::Val(v)) => match self.value(p, v) {
                        Some((vp, dv)) => dv
                            .expr
                            .as_ref()
                            .map(|x| self.is_const_true(vp, x, depth - 1))
                            .unwrap_or(false),
                        None => false,
                    },
                    Some(S::Abs(_)) => self.is_const_true(p, head, depth - 1),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    /// Source location of a choice. damlc 3.x leaves `TemplateChoice.location`
    /// empty and puts it on the lifted body value instead.
    fn choice_location(
        &self,
        p: &'a LoadedPackage,
        module: &str,
        c: &'a lf::TemplateChoice,
    ) -> Option<String> {
        if let Some(l) = self.location(p, module, c.location.as_ref()) {
            return Some(l);
        }
        if let Some(u) = c.update.as_ref() {
            let (head, _) = p.app_spine(u);
            if let Some(lf::expr::Sum::Val(v)) = &head.sum {
                if let Some((vp, dv)) = self.value(p, v) {
                    let q = p.value_ref(v);
                    if let Some(l) = self.location(vp, &q.module, dv.location.as_ref()) {
                        return Some(l);
                    }
                }
            }
        }
        // Fall back to the choice argument record (named after the choice,
        // declared at the choice's `with` block).
        let (dp, dt) = self.data_type(p, c.arg_binder.as_ref()?.r#type.as_ref()?)?;
        self.location(dp, module, dt.location.as_ref())
    }

    /// For `$$sc_T_3 this arg` (a compiler-lifted helper) return the helper's
    /// body, so reports show what the controller actually is.
    fn inline_lifted(
        &self,
        p: &'a LoadedPackage,
        e: &'a lf::Expr,
    ) -> (&'a LoadedPackage, &'a lf::Expr) {
        let (head, _) = p.app_spine(e);
        if let Some(lf::expr::Sum::Val(v)) = &head.sum {
            if p.value_ref(v).name.starts_with('$') {
                if let Some((vp, dv)) = self.value(p, v) {
                    if let Some(body) = &dv.expr {
                        return (vp, body);
                    }
                }
            }
        }
        (p, e)
    }

    /// `e` printed as `damlc inspect` prints it at detail level -2 (no
    /// types), on one line, with a compiler-lifted helper inlined.
    pub fn expr_text(&self, p: &'a LoadedPackage, e: &'a lf::Expr) -> String {
        let (vp, body) = self.inline_lifted(p, e);
        let pr = crate::pretty::Printer { p: vp, level: -2 };
        crate::pretty::Printer::render(pr.expr(body, 0), 200)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The data type definition with this absolute (package id, module, name).
    pub fn data_type_by_key(
        &self,
        (pid, m, n): &(String, String, String),
    ) -> Option<(&'a LoadedPackage, &'a lf::DefDataType)> {
        let owner = *self.by_id.get(pid.as_str())?;
        let module = owner
            .pkg
            .modules
            .iter()
            .find(|x| owner.dname(x.name_interned_dname) == *m)?;
        let dt = module
            .data_types
            .iter()
            .find(|d| owner.dname(d.name_interned_dname) == *n)?;
        Some((owner, dt))
    }

    /// The template with this absolute (package id, module, name), unless it
    /// lives in an SDK package.
    pub fn template_by_key(
        &self,
        (pid, m, n): &(String, String, String),
    ) -> Option<(&'a LoadedPackage, &'a lf::DefTemplate)> {
        let owner = *self.by_id.get(pid.as_str())?;
        if is_sdk_package(&owner.name()) {
            return None;
        }
        let module = owner
            .pkg
            .modules
            .iter()
            .find(|x| owner.dname(x.name_interned_dname) == *m)?;
        let t = module
            .templates
            .iter()
            .find(|t| owner.dname(t.tycon_interned_dname) == *n)?;
        Some((owner, t))
    }

    /// Templates in non-SDK packages that implement the interface. Where
    /// several versions of one package name carry the same template, only
    /// the highest version is returned: with smart contract upgrades they are
    /// one template, and every `--with` DAR brings its own copy of its
    /// dependencies.
    pub fn implementers_of(&self, i: &(String, String, String)) -> Vec<(String, String, String)> {
        let mut out: Vec<(String, String, String)> = Vec::new();
        // (package name, module, template) -> (version, index in `out`)
        let mut seen: HashMap<(String, String, String), (Vec<u64>, usize)> = HashMap::new();
        let ver = |s: &str| -> Vec<u64> { s.split('.').map(|x| x.parse().unwrap_or(0)).collect() };
        for p in &self.pkgs {
            if is_sdk_package(&p.name()) {
                continue;
            }
            for m in &p.pkg.modules {
                for t in &m.templates {
                    if t.implements
                        .iter()
                        .any(|x| p.tycon(x.interface.as_ref()).absolute(&p.id) == *i)
                    {
                        let key = (
                            p.id.clone(),
                            p.dname(m.name_interned_dname),
                            p.dname(t.tycon_interned_dname),
                        );
                        let by_name = (p.name(), key.1.clone(), key.2.clone());
                        let v = ver(&p.version());
                        match seen.get(&by_name) {
                            Some((old, _)) if *old >= v => {}
                            Some((_, idx)) => {
                                let idx = *idx;
                                out[idx] = key;
                                seen.insert(by_name, (v, idx));
                            }
                            None => {
                                seen.insert(by_name, (v, out.len()));
                                out.push(key);
                            }
                        }
                    }
                }
            }
        }
        out
    }

    /// The interface with this absolute (package id, module, name).
    pub fn interface_by_key(
        &self,
        (pid, m, n): &(String, String, String),
    ) -> Option<(&'a LoadedPackage, &'a lf::DefInterface)> {
        let owner = *self.by_id.get(pid.as_str())?;
        let module = owner
            .pkg
            .modules
            .iter()
            .find(|x| owner.dname(x.name_interned_dname) == *m)?;
        let i = module
            .interfaces
            .iter()
            .find(|i| owner.dname(i.tycon_interned_dname) == *n)?;
        Some((owner, i))
    }

    /// The data type definition behind a `Con` type.
    pub fn data_type(
        &self,
        p: &'a LoadedPackage,
        ty: &'a lf::Type,
    ) -> Option<(&'a LoadedPackage, &'a lf::DefDataType)> {
        let Some(lf::r#type::Sum::Con(c)) = &p.ty(ty).sum else {
            return None;
        };
        let (pid, m, n) = p.tycon(c.tycon.as_ref()).absolute(&p.id);
        let owner = *self.by_id.get(pid.as_str())?;
        let module = owner
            .pkg
            .modules
            .iter()
            .find(|x| owner.dname(x.name_interned_dname) == m)?;
        let dt = module
            .data_types
            .iter()
            .find(|d| owner.dname(d.name_interned_dname) == n)?;
        Some((owner, dt))
    }

    /// Fields of the choice argument record whose type is `ContractId _`.
    fn contract_id_fields(
        &self,
        p: &LoadedPackage,
        arg_ty: Option<&lf::Type>,
    ) -> Vec<(String, String)> {
        use lf::r#type::Sum as T;
        let Some(ty) = arg_ty else { return vec![] };
        let Some(T::Con(c)) = &p.ty(ty).sum else {
            return vec![];
        };
        let q = p.tycon(c.tycon.as_ref());
        let (pid, m, n) = q.absolute(&p.id);
        let Some(owner) = self.by_id.get(pid.as_str()) else {
            return vec![];
        };
        for module in &owner.pkg.modules {
            if owner.dname(module.name_interned_dname) != m {
                continue;
            }
            for dt in &module.data_types {
                if owner.dname(dt.name_interned_dname) != n {
                    continue;
                }
                if let Some(lf::def_data_type::DataCons::Record(r)) = &dt.data_cons {
                    return r
                        .fields
                        .iter()
                        .filter_map(|f| {
                            let (head, args) = type_spine(owner, f.r#type.as_ref()?);
                            match &head.sum {
                                Some(T::Builtin(b))
                                    if b.builtin == lf::BuiltinType::ContractId as i32 =>
                                {
                                    let target = args
                                        .first()
                                        .map(|a| {
                                            crate::pretty::Printer {
                                                p: owner,
                                                level: -1,
                                            }
                                            .ty(a, 0)
                                        })
                                        .map(|d| crate::pretty::Printer::render(d, 200))
                                        .unwrap_or_default();
                                    Some((owner.id(f.field_interned_str), target))
                                }
                                _ => None,
                            }
                        })
                        .collect();
                }
            }
        }
        vec![]
    }

    pub fn audit_choice(
        &self,
        p: &'a LoadedPackage,
        module: &str,
        owner: &str,
        is_interface: bool,
        c: &'a lf::TemplateChoice,
        findings: &mut Vec<Finding>,
    ) -> ChoiceSummary {
        let cname = p.id(c.name_interned_str);
        let subject = format!("{module}:{owner}/{cname}");
        let loc = self.choice_location(p, module, c);
        let controllers = c
            .controllers
            .as_ref()
            .map(|e| self.expr_text(p, e))
            .unwrap_or_default();
        let effects = c
            .update
            .as_ref()
            .map(|u| self.effects(p, u))
            .unwrap_or_default();
        let mut f = |rule, severity, message: String| {
            findings.push(Finding {
                rule,
                severity,
                subject: subject.clone(),
                location: loc.clone(),
                message,
            })
        };

        // Flexible controller: the controller depends on the choice argument,
        // i.e. the exerciser chooses who the controller is.
        if let (Some(ctrl), Some(arg)) = (&c.controllers, &c.arg_binder) {
            let arg_name = p.id(arg.var_interned_str);
            if self.depends_on(p, ctrl, &arg_name, 8) {
                f(
                    "flexible-controller",
                    Severity::High,
                    format!(
                        "controller is computed from the choice argument `{arg_name}` ({controllers}); \
                         any party that can see the contract can exercise this choice by naming itself"
                    ),
                );
            }
        }

        // Non-consuming choices that create contracts can be exercised any
        // number of times on the same contract, each time using the
        // signatories' authority.
        if !c.consuming && cname != "Archive" {
            let creates: Vec<String> = effects
                .iter()
                .filter_map(|(e, via)| match e {
                    Effect::Create(t) | Effect::CreateInterface(t) => Some(format!("{t} ({via})")),
                    _ => None,
                })
                .collect();
            if !creates.is_empty() {
                f(
                    "nonconsuming-create",
                    Severity::High,
                    format!(
                        "non-consuming choice creates contracts [{}]; it can be exercised repeatedly on the same contract \
                         with the signatories' authority (unbounded minting / duplication)",
                        creates.join(", ")
                    ),
                );
            }
        }

        // Caller-supplied contract ids that are fetched or archived.
        let cid_fields =
            self.contract_id_fields(p, c.arg_binder.as_ref().and_then(|a| a.r#type.as_ref()));
        if !cid_fields.is_empty() {
            let used: Vec<String> = effects
                .keys()
                .filter_map(|e| match e {
                    Effect::Fetch(t) | Effect::FetchInterface(t) => Some(format!("fetch {t}")),
                    Effect::Exercise(t, ch) if ch == "Archive" => Some(format!("archive {t}")),
                    _ => None,
                })
                .collect();
            if !used.is_empty() {
                let fields: Vec<String> = cid_fields
                    .iter()
                    .map(|(n, t)| format!("{n} : ContractId {t}"))
                    .collect();
                f(
                    "caller-supplied-contract-id",
                    Severity::Medium,
                    format!(
                        "choice takes contract ids from the caller [{}] and does [{}]; check that the fetched contract's \
                         owner/issuer/etc. are validated against this contract, otherwise a caller can pass in someone else's contract",
                        fields.join(", "),
                        used.join(", ")
                    ),
                );
            }
        }

        for (eff, via) in &effects {
            if let Effect::Builtin(b) = eff {
                if let Some((sev, why)) = BF::from_str_name(b).and_then(interesting_builtin) {
                    f("dangerous-builtin", sev, format!("{b}: {why} ({via})"));
                }
            }
        }

        if is_interface && cname != "Archive" {
            f(
                "interface-choice",
                Severity::Info,
                "interface choice: its controller is fixed by the interface, but what it does depends on the method \
                 implementations of every template that implements the interface (including templates in other packages, \
                 added later)"
                    .into(),
            );
        }

        ChoiceSummary {
            template: format!("{module}:{owner}"),
            choice: cname,
            consuming: c.consuming,
            location: loc,
            controllers,
            effects: effects
                .into_iter()
                .map(|(k, v)| (k.to_string(), v))
                .collect(),
        }
    }

    pub fn audit_package(
        &self,
        p: &'a LoadedPackage,
        findings: &mut Vec<Finding>,
    ) -> Vec<ChoiceSummary> {
        let mut summaries = Vec::new();
        for m in &p.pkg.modules {
            let module = p.dname(m.name_interned_dname);
            for tp in &m.templates {
                let tname = p.dname(tp.tycon_interned_dname);
                let subject = format!("{module}:{tname}");
                let loc = self.location(p, &module, tp.location.as_ref());
                match &tp.precond {
                    None => findings.push(Finding {
                        rule: "missing-ensure",
                        severity: Severity::Medium,
                        subject: subject.clone(),
                        location: loc.clone(),
                        message: "template has no `ensure` clause: any field values (zero or negative amounts, \
                                  empty names, issuer == owner, ...) can be created"
                            .into(),
                    }),
                    Some(e) if self.is_const_true(p, e, 12) => findings.push(Finding {
                        rule: "missing-ensure",
                        severity: Severity::Medium,
                        subject: subject.clone(),
                        location: loc.clone(),
                        message: "template precondition always evaluates to `True` (no `ensure` clause in the source): \
                                  any field values (zero or negative amounts, issuer == owner, ...) can be created"
                            .into(),
                    }),
                    _ => {}
                }
                for c in &tp.choices {
                    summaries.push(self.audit_choice(p, &module, &tname, false, c, findings));
                }
            }
            for i in &m.interfaces {
                let iname = p.dname(i.tycon_interned_dname);
                for c in &i.choices {
                    summaries.push(self.audit_choice(p, &module, &iname, true, c, findings));
                }
            }
        }
        summaries
    }

    /// Package-level checks: integrity, LF version, dependency inventory.
    pub fn audit_dar(&self, findings: &mut Vec<Finding>) {
        let mut names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for p in &self.pkgs {
            let subject = format!(
                "package {} ({}-{})",
                &p.id[..12.min(p.id.len())],
                p.name(),
                p.version()
            );
            if !p.hash_ok() {
                findings.push(Finding {
                    rule: "package-hash-mismatch",
                    severity: Severity::Critical,
                    subject: subject.clone(),
                    location: Some(p.source.clone()),
                    message: format!(
                        "archive claims package id {} but sha256(payload) is {}: the dalf was modified after compilation",
                        p.id, p.computed_hash
                    ),
                });
            }
            if p.lf_minor == "dev" {
                findings.push(Finding {
                    rule: "dev-lf-version",
                    severity: Severity::High,
                    subject: subject.clone(),
                    location: Some(p.source.clone()),
                    message: "compiled for Daml-LF 2.dev, an unstable version that production ledgers reject".into(),
                });
            }
            names.entry(p.name()).or_default().insert(p.id.clone());
        }
        for (name, ids) in names {
            if ids.len() > 1 {
                findings.push(Finding {
                    rule: "duplicate-package-name",
                    severity: Severity::Info,
                    subject: format!("package name {name}"),
                    location: None,
                    message: format!(
                        "{} different packages share this name (versions/upgrades): {:?}",
                        ids.len(),
                        ids
                    ),
                });
            }
        }
    }
}

pub fn is_sdk_package(name: &str) -> bool {
    name.starts_with("daml-prim")
        || name.starts_with("daml-stdlib")
        || name.starts_with("ghc-stdlib")
}

/// `T a b` (as nested `TApp`s or as a `Con`/`Builtin` with args) -> (`T`, [a, b]).
fn type_spine<'a>(p: &'a LoadedPackage, t: &'a lf::Type) -> (&'a lf::Type, Vec<&'a lf::Type>) {
    use lf::r#type::Sum as T;
    let mut cur = p.ty(t);
    let mut rev = Vec::new();
    while let Some(T::Tapp(a)) = &cur.sum {
        match (a.lhs.as_deref(), a.rhs.as_deref()) {
            (Some(l), Some(r)) => {
                rev.push(p.ty(r));
                cur = p.ty(l);
            }
            _ => break,
        }
    }
    let mut args: Vec<&'a lf::Type> = match &cur.sum {
        Some(T::Builtin(b)) => b.args.iter().map(|x| p.ty(x)).collect(),
        Some(T::Con(c)) => c.args.iter().map(|x| p.ty(x)).collect(),
        _ => vec![],
    };
    args.extend(rev.into_iter().rev());
    (cur, args)
}
