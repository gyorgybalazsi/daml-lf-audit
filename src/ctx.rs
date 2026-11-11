//! Interning. A Daml-LF 2 package stores every identifier once, in
//! `Package.interned_strings`; everything else refers to it by index.
//! Dotted names (`Bank.Sloppy`), types, kinds and (since LF 2.2) whole
//! expressions are interned too. These helpers undo the interning.

use crate::archive::LoadedPackage;
use crate::proto::daml_lf_2::{self as lf, self_or_imported_package_id as pid};

/// Daml-LF identifiers may only contain `[A-Za-z0-9_$]`, so damlc mangles
/// Daml names: `$` becomes `$$`, any other character becomes `$uXXXX` (or
/// `$UXXXXXXXX`). E.g. the record selector `$sel:owner:Iou` is stored as
/// `$$sel$u003aowner$u003aIou`. `damlc inspect` prints unmangled names.
pub fn unmangle(s: &str) -> String {
    if !s.contains('$') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('$') => out.push('$'),
            Some(u @ ('u' | 'U')) => {
                let n = if u == 'u' { 4 } else { 8 };
                let hex: String = (0..n).filter_map(|_| it.next()).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(ch) => out.push(ch),
                    None => return s.to_string(),
                }
            }
            _ => return s.to_string(),
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PkgRef {
    SelfPkg,
    Imported(String),
}

/// A fully qualified reference: package, module, name.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QName {
    pub pkg: PkgRef,
    pub module: String,
    pub name: String,
}

impl QName {
    /// Make a reference absolute, so names from different packages compare.
    pub fn absolute(&self, self_id: &str) -> (String, String, String) {
        let p = match &self.pkg {
            PkgRef::SelfPkg => self_id.to_string(),
            PkgRef::Imported(p) => p.clone(),
        };
        (p, self.module.clone(), self.name.clone())
    }
}

impl LoadedPackage {
    pub fn s(&self, i: i32) -> &str {
        self.pkg
            .interned_strings
            .get(i as usize)
            .map(|s| s.as_str())
            .unwrap_or("<bad-interned-string>")
    }

    /// An interned identifier, unmangled (see `unmangle`).
    pub fn id(&self, i: i32) -> String {
        unmangle(self.s(i))
    }

    pub fn dname(&self, i: i32) -> String {
        match self.pkg.interned_dotted_names.get(i as usize) {
            Some(d) => d
                .segments_interned_str
                .iter()
                .map(|&s| unmangle(self.s(s)))
                .collect::<Vec<_>>()
                .join("."),
            None => "<bad-interned-dname>".into(),
        }
    }

    pub fn pkg_ref(&self, r: Option<&lf::SelfOrImportedPackageId>) -> PkgRef {
        match r.and_then(|r| r.sum.as_ref()) {
            Some(pid::Sum::SelfPackageId(_)) | None => PkgRef::SelfPkg,
            Some(pid::Sum::ImportedPackageIdInternedStr(i)) => PkgRef::Imported(self.s(*i).into()),
            Some(pid::Sum::PackageImportId(i)) => {
                let id = match &self.pkg.imports_sum {
                    Some(lf::package::ImportsSum::PackageImports(imps)) => {
                        imps.imported_packages.get(*i as usize).cloned()
                    }
                    _ => None,
                };
                PkgRef::Imported(id.unwrap_or_else(|| format!("<bad-import-{i}>")))
            }
        }
    }

    pub fn module_ref(&self, m: Option<&lf::ModuleId>) -> (PkgRef, String) {
        match m {
            Some(m) => (
                self.pkg_ref(m.package_id.as_ref()),
                self.dname(m.module_name_interned_dname),
            ),
            None => (PkgRef::SelfPkg, "<no-module>".into()),
        }
    }

    pub fn qname(&self, m: Option<&lf::ModuleId>, name_dname: i32) -> QName {
        let (pkg, module) = self.module_ref(m);
        QName {
            pkg,
            module,
            name: self.dname(name_dname),
        }
    }

    pub fn tycon(&self, t: Option<&lf::TypeConId>) -> QName {
        match t {
            Some(t) => self.qname(t.module.as_ref(), t.name_interned_dname),
            None => QName {
                pkg: PkgRef::SelfPkg,
                module: "?".into(),
                name: "?".into(),
            },
        }
    }

    pub fn value_ref(&self, v: &lf::ValueId) -> QName {
        self.qname(v.module.as_ref(), v.name_interned_dname)
    }

    /// Follow `interned_type` indirections.
    pub fn ty<'a>(&'a self, mut t: &'a lf::Type) -> &'a lf::Type {
        while let Some(lf::r#type::Sum::InternedType(i)) = &t.sum {
            match self.pkg.interned_types.get(*i as usize) {
                Some(n) => t = n,
                None => break,
            }
        }
        t
    }

    /// Follow `interned_expr` indirections.
    pub fn expr<'a>(&'a self, mut e: &'a lf::Expr) -> &'a lf::Expr {
        while let Some(lf::expr::Sum::InternedExpr(i)) = &e.sum {
            match self.pkg.interned_exprs.get(*i as usize) {
                Some(n) => e = n,
                None => break,
            }
        }
        e
    }

    pub fn kind<'a>(&'a self, mut k: &'a lf::Kind) -> &'a lf::Kind {
        while let Some(lf::kind::Sum::InternedKind(i)) = &k.sum {
            match self.pkg.interned_kinds.get(*i as usize) {
                Some(n) => k = n,
                None => break,
            }
        }
        k
    }

    /// Call `f` on `e` and, recursively, on every sub-expression (interning
    /// resolved). Types are not visited.
    pub fn walk_expr<'a>(&'a self, e: &'a lf::Expr, f: &mut dyn FnMut(&'a lf::Expr)) {
        let e = self.expr(e);
        f(e);
        for c in self.children(e) {
            self.walk_expr(c, f);
        }
    }

    /// Immediate sub-expressions of `e` (including those inside updates,
    /// case alternatives and let bindings).
    pub fn children<'a>(&'a self, e: &'a lf::Expr) -> Vec<&'a lf::Expr> {
        use lf::expr::Sum as S;
        let e = self.expr(e);
        let mut v: Vec<&'a lf::Expr> = Vec::new();
        fn o<'a>(v: &mut Vec<&'a lf::Expr>, x: &'a Option<Box<lf::Expr>>) {
            if let Some(x) = x {
                v.push(x)
            }
        }
        let Some(sum) = &e.sum else { return v };
        match sum {
            S::VarInternedStr(_)
            | S::Val(_)
            | S::Builtin(_)
            | S::BuiltinCon(_)
            | S::BuiltinLit(_)
            | S::EnumCon(_)
            | S::Nil(_)
            | S::OptionalNone(_)
            | S::TypeRep(_)
            | S::InternedExpr(_)
            | S::Experimental(_) => {}
            S::RecCon(r) => v.extend(r.fields.iter().filter_map(|x| x.expr.as_ref())),
            S::RecProj(r) => o(&mut v, &r.record),
            S::RecUpd(r) => {
                o(&mut v, &r.record);
                o(&mut v, &r.update)
            }
            S::VariantCon(x) => o(&mut v, &x.variant_arg),
            S::StructCon(s) => v.extend(s.fields.iter().filter_map(|x| x.expr.as_ref())),
            S::StructProj(s) => o(&mut v, &s.r#struct),
            S::StructUpd(s) => {
                o(&mut v, &s.r#struct);
                o(&mut v, &s.update)
            }
            S::App(a) => {
                o(&mut v, &a.fun);
                v.extend(a.args.iter())
            }
            S::TyApp(a) => o(&mut v, &a.expr),
            S::Abs(a) => o(&mut v, &a.body),
            S::TyAbs(a) => o(&mut v, &a.body),
            S::Case(c) => {
                o(&mut v, &c.scrut);
                v.extend(c.alts.iter().filter_map(|a| a.body.as_ref()))
            }
            S::Let(b) => block(&mut v, b),
            S::Cons(c) => {
                v.extend(c.front.iter());
                o(&mut v, &c.tail)
            }
            S::Update(u) => {
                use lf::update::Sum as U;
                match u.sum.as_ref() {
                    Some(U::Pure(p)) => o(&mut v, &p.expr),
                    Some(U::Block(b)) => block(&mut v, b),
                    Some(U::Create(c)) => o(&mut v, &c.expr),
                    Some(U::CreateInterface(c)) => o(&mut v, &c.expr),
                    Some(U::Exercise(x)) => {
                        o(&mut v, &x.cid);
                        o(&mut v, &x.arg)
                    }
                    Some(U::ExerciseInterface(x)) => {
                        o(&mut v, &x.cid);
                        o(&mut v, &x.arg);
                        o(&mut v, &x.guard)
                    }
                    Some(U::ExerciseByKey(x)) => {
                        o(&mut v, &x.key);
                        o(&mut v, &x.arg)
                    }
                    Some(U::Fetch(x)) => o(&mut v, &x.cid),
                    Some(U::FetchInterface(x)) => o(&mut v, &x.cid),
                    Some(U::UnpackTemplate(x)) => o(&mut v, &x.cid),
                    Some(U::UnpackInterface(x)) => o(&mut v, &x.cid),
                    Some(U::EmbedExpr(x)) => o(&mut v, &x.body),
                    Some(U::TryCatch(x)) => {
                        o(&mut v, &x.try_expr);
                        o(&mut v, &x.catch_expr)
                    }
                    Some(U::LedgerTimeLt(x)) => v.push(x),
                    Some(U::GetTime(_))
                    | Some(U::QueryNByKey(_))
                    | Some(U::FetchByKey(_))
                    | None => {}
                }
            }
            S::OptionalSome(x) => o(&mut v, &x.value),
            S::ToAny(x) => o(&mut v, &x.expr),
            S::FromAny(x) => o(&mut v, &x.expr),
            S::ToAnyException(x) => o(&mut v, &x.expr),
            S::FromAnyException(x) => o(&mut v, &x.expr),
            S::Throw(x) => o(&mut v, &x.exception_expr),
            S::ToInterface(x) => o(&mut v, &x.template_expr),
            S::FromInterface(x) => o(&mut v, &x.interface_expr),
            S::CallInterface(x) => o(&mut v, &x.interface_expr),
            S::SignatoryInterface(x) => o(&mut v, &x.expr),
            S::ObserverInterface(x) => o(&mut v, &x.expr),
            S::ViewInterface(x) => o(&mut v, &x.expr),
            S::UnsafeFromInterface(x) => {
                o(&mut v, &x.contract_id_expr);
                o(&mut v, &x.interface_expr)
            }
            S::InterfaceTemplateTypeRep(x) => o(&mut v, &x.expr),
            S::ToRequiredInterface(x) => o(&mut v, &x.expr),
            S::FromRequiredInterface(x) => o(&mut v, &x.expr),
            S::UnsafeFromRequiredInterface(x) => {
                o(&mut v, &x.contract_id_expr);
                o(&mut v, &x.interface_expr)
            }
            S::ChoiceController(x) => {
                o(&mut v, &x.contract_expr);
                o(&mut v, &x.choice_arg_expr)
            }
            S::ChoiceObserver(x) => {
                o(&mut v, &x.contract_expr);
                o(&mut v, &x.choice_arg_expr)
            }
        }
        fn block<'a>(v: &mut Vec<&'a lf::Expr>, b: &'a lf::Block) {
            v.extend(b.bindings.iter().filter_map(|x| x.bound.as_ref()));
            if let Some(x) = &b.body {
                v.push(x)
            }
        }
        v
    }

    /// Split an application spine `f @t1 a1 a2` into `(f, [a1, a2])`
    /// (type arguments dropped).
    pub fn app_spine<'a>(&'a self, e: &'a lf::Expr) -> (&'a lf::Expr, Vec<&'a lf::Expr>) {
        use lf::expr::Sum as S;
        let mut cur = self.expr(e);
        let mut rev: Vec<Vec<&'a lf::Expr>> = Vec::new();
        loop {
            match cur.sum.as_ref() {
                Some(S::App(a)) if a.fun.is_some() => {
                    rev.push(a.args.iter().collect());
                    cur = self.expr(a.fun.as_deref().unwrap());
                }
                Some(S::TyApp(a)) if a.expr.is_some() => {
                    cur = self.expr(a.expr.as_deref().unwrap())
                }
                _ => break,
            }
        }
        (cur, rev.into_iter().rev().flatten().collect())
    }

    /// Peel `/\ a. \ x. let d = .. in \ y. body` into `([x, y], body)`.
    /// damlc (3.x) often interleaves `let` between lambdas; those let-bound
    /// expressions are returned too so callers can still inspect them.
    pub fn lambdas<'a>(&'a self, e: &'a lf::Expr) -> (Vec<String>, &'a lf::Expr) {
        let (p, b, _) = self.lambdas_with_lets(e);
        (p, b)
    }

    pub fn lambdas_with_lets<'a>(
        &'a self,
        e: &'a lf::Expr,
    ) -> (Vec<String>, &'a lf::Expr, Vec<&'a lf::Expr>) {
        use lf::expr::Sum as S;
        let mut cur = self.expr(e);
        let mut params = Vec::new();
        let mut lets = Vec::new();
        loop {
            match cur.sum.as_ref() {
                Some(S::Abs(a)) if a.body.is_some() => {
                    params.extend(a.param.iter().map(|p| self.id(p.var_interned_str)));
                    cur = self.expr(a.body.as_deref().unwrap());
                }
                Some(S::TyAbs(a)) if a.body.is_some() => {
                    cur = self.expr(a.body.as_deref().unwrap())
                }
                Some(S::Let(_)) => {
                    // only look through lets that lead to another lambda
                    let mut inner = cur;
                    let mut bound = Vec::new();
                    while let Some(S::Let(b)) = inner.sum.as_ref() {
                        bound.extend(b.bindings.iter().filter_map(|x| x.bound.as_ref()));
                        match b.body.as_deref() {
                            Some(x) => inner = self.expr(x),
                            None => break,
                        }
                    }
                    if matches!(inner.sum, Some(S::Abs(_))) {
                        lets.extend(bound);
                        cur = inner;
                    } else {
                        break;
                    }
                }
                _ => break,
            }
        }
        (params, cur, lets)
    }
}
