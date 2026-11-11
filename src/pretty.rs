//! A Rust re-implementation of `damlc inspect`'s pretty printer
//! (`DA.Daml.LF.Ast.Pretty` in the daml repo), working directly on the
//! protobuf structures. It shows that `damlc inspect` output is nothing more
//! than the .dalf protobuf with interning undone, printed in a Haskell-ish
//! concrete syntax.
//!
//! Detail levels follow damlc's `--detail` flag:
//!  -2: no types, kinds, package ids or locations
//!  -1: no package ids or locations
//!   0: (default) no locations
//!   1: everything

use crate::archive::LoadedPackage;
use crate::ctx::{PkgRef, QName};
use crate::proto::daml_lf_2::{self as lf, BuiltinFunction as BF, BuiltinType as BT};
use pretty::RcDoc;

type D = RcDoc<'static, ()>;

const P_HIGHEST: i32 = 1000;
const P_EAPP: i32 = 2;
const P_ELAM: i32 = 0;
const P_TAPP: i32 = 2;
const P_TFUN: i32 = 1;
const P_TFORALL: i32 = 0;
const P_PARAM: i32 = 1;
const P_BINDING: i32 = 0;

fn t<S: Into<String>>(s: S) -> D {
    RcDoc::text(s.into())
}
fn hsep(xs: Vec<D>) -> D {
    RcDoc::intersperse(xs.into_iter().filter(|d| !is_nil(d)), RcDoc::space())
}
fn sep(xs: Vec<D>) -> D {
    RcDoc::intersperse(xs, RcDoc::line()).group()
}
fn vcat(xs: Vec<D>) -> D {
    RcDoc::intersperse(xs, RcDoc::hardline())
}
fn hang(a: D, n: isize, b: D) -> D {
    a.append(RcDoc::line().append(b).nest(n)).group()
}
/// `a $$ nest n b`
fn above(a: D, n: isize, b: D) -> D {
    a.append(RcDoc::hardline().append(b).nest(n))
}
fn parens_if(c: bool, d: D) -> D {
    if c {
        t("(").append(d).append(t(")"))
    } else {
        d
    }
}
fn is_nil(d: &D) -> bool {
    matches!(&**d, pretty::Doc::Nil)
}
/// Space-joins two docs, like Haskell's `<->` (which drops empty sides).
fn sp(a: D, b: D) -> D {
    if is_nil(&a) {
        b
    } else if is_nil(&b) {
        a
    } else {
        a.append(RcDoc::space()).append(b)
    }
}

enum Arg<'a> {
    Ty(&'a lf::Type),
    Tm(&'a lf::Expr),
    Doc(D),
}

pub struct Printer<'a> {
    pub p: &'a LoadedPackage,
    pub level: i32,
}

impl<'a> Printer<'a> {
    fn has_types(&self) -> bool {
        self.level >= -1
    }
    fn has_pkg_ids(&self) -> bool {
        self.level >= 0
    }
    fn has_locations(&self) -> bool {
        self.level >= 1
    }

    // ---------- names ----------

    fn module_ref(&self, pkg: &PkgRef, module: &str) -> String {
        match pkg {
            PkgRef::Imported(id) if self.has_pkg_ids() => format!("{id}:{module}"),
            _ => module.to_string(),
        }
    }
    fn q(&self, q: &QName) -> D {
        t(format!("{}:{}", self.module_ref(&q.pkg, &q.module), q.name))
    }
    fn tycon(&self, c: Option<&lf::TypeConId>) -> D {
        self.q(&self.p.tycon(c))
    }

    // ---------- kinds & types ----------

    fn kind(&self, k: &lf::Kind, prec: i32) -> D {
        use lf::kind::Sum as K;
        match self.p.kind(k).sum.as_ref() {
            Some(K::Star(_)) | None => t("*"),
            Some(K::Nat(_)) => t("nat"),
            Some(K::Arrow(a)) => {
                // Arrow { params: [k1..kn], result } == k1 -> ... -> kn -> result
                let mut d = a
                    .result
                    .as_deref()
                    .map(|r| self.kind(r, 0))
                    .unwrap_or(t("*"));
                for p in a.params.iter().rev() {
                    d = sp(sp(self.kind(p, 1), t("->")), d);
                }
                parens_if(prec > 0, d)
            }
            Some(K::InternedKind(_)) => unreachable!(),
        }
    }

    fn builtin_type(&self, b: i32) -> &'static str {
        match BT::try_from(b) {
            Ok(BT::Int64) => "Int64",
            Ok(BT::Numeric) => "Numeric",
            Ok(BT::Text) => "Text",
            Ok(BT::Timestamp) => "Timestamp",
            Ok(BT::Party) => "Party",
            Ok(BT::Unit) => "Unit",
            Ok(BT::Bool) => "Bool",
            Ok(BT::List) => "List",
            Ok(BT::Update) => "Update",
            Ok(BT::Date) => "Date",
            Ok(BT::ContractId) => "ContractId",
            Ok(BT::Optional) => "Optional",
            Ok(BT::Textmap) => "TextMap",
            Ok(BT::Genmap) => "GenMap",
            Ok(BT::Arrow) => "(->)",
            Ok(BT::Any) => "Any",
            Ok(BT::TypeRep) => "TypeRep",
            Ok(BT::RoundingMode) => "RoundingMode",
            Ok(BT::Bignumeric) => "BigNumeric",
            Ok(BT::AnyException) => "AnyException",
            Ok(BT::FailureCategory) => "FailureCategory",
            Err(_) => "<unknown-builtin-type>",
        }
    }

    /// `head a1 a2 ...` at type-application precedence.
    fn ty_apps(&self, head: D, args: &[lf::Type], prec: i32) -> D {
        if args.is_empty() {
            return head;
        }
        let mut xs = vec![head];
        xs.extend(args.iter().map(|a| self.ty(a, P_TAPP + 1)));
        parens_if(prec > P_TAPP, hsep(xs))
    }

    pub fn ty(&self, ty: &lf::Type, prec: i32) -> D {
        use lf::r#type::Sum as T;
        let ty = self.p.ty(ty);
        match ty.sum.as_ref() {
            None => t("<no-type>"),
            Some(T::Var(v)) => self.ty_apps(t(self.p.id(v.var_interned_str)), &v.args, prec),
            Some(T::Con(c)) => self.ty_apps(self.tycon(c.tycon.as_ref()), &c.args, prec),
            Some(T::Syn(s)) => {
                let q = s
                    .tysyn
                    .as_ref()
                    .map(|s| self.p.qname(s.module.as_ref(), s.name_interned_dname))
                    .unwrap();
                self.ty_apps(self.q(&q), &s.args, prec)
            }
            Some(T::Builtin(b)) => {
                if b.builtin == BT::Arrow as i32 && b.args.len() == 2 {
                    parens_if(
                        prec > P_TFUN,
                        sp(
                            sp(self.ty(&b.args[0], P_TFUN + 1), t("->")),
                            self.ty(&b.args[1], P_TFUN),
                        ),
                    )
                } else {
                    self.ty_apps(t(self.builtin_type(b.builtin)), &b.args, prec)
                }
            }
            Some(T::Forall(f)) => {
                // damlc merges nested foralls: forall a. forall b. t == forall a b. t
                let mut vs: Vec<D> = f
                    .vars
                    .iter()
                    .map(|v| self.ty_var_kind(v, P_PARAM))
                    .collect();
                let mut body_ty = f.body.as_deref();
                while let Some(T::Forall(inner)) = body_ty.and_then(|b| self.p.ty(b).sum.as_ref()) {
                    vs.extend(inner.vars.iter().map(|v| self.ty_var_kind(v, P_PARAM)));
                    body_ty = inner.body.as_deref();
                }
                let vars = hsep(vs);
                let body = body_ty.map(|b| self.ty(b, P_TFORALL)).unwrap_or(t("?"));
                parens_if(
                    prec > P_TFORALL,
                    sp(
                        t("forall")
                            .append(RcDoc::space())
                            .append(vars)
                            .append(t(".")),
                        body,
                    ),
                )
            }
            Some(T::Struct(s)) => self.struct_like(
                s.fields
                    .iter()
                    .map(|f| {
                        (
                            self.p.id(f.field_interned_str).to_string(),
                            f.r#type.as_ref().map(|x| self.ty(x, 0)).unwrap_or(t("?")),
                        )
                    })
                    .collect(),
                ":",
            ),
            Some(T::Nat(n)) => t(n.to_string()),
            Some(T::Tapp(a)) => {
                // Arrow applied to two arguments prints infix.
                if let (Some(lhs), Some(rhs)) = (a.lhs.as_deref(), a.rhs.as_deref()) {
                    if let Some(T::Tapp(inner)) = self.p.ty(lhs).sum.as_ref() {
                        if let (Some(T::Builtin(b)), Some(arg1)) = (
                            inner.lhs.as_deref().and_then(|x| self.p.ty(x).sum.as_ref()),
                            inner.rhs.as_deref(),
                        ) {
                            if b.builtin == BT::Arrow as i32 && b.args.is_empty() {
                                return parens_if(
                                    prec > P_TFUN,
                                    sp(
                                        sp(self.ty(arg1, P_TFUN + 1), t("->")),
                                        self.ty(rhs, P_TFUN),
                                    ),
                                );
                            }
                        }
                    }
                    parens_if(
                        prec > P_TAPP,
                        sp(self.ty(lhs, P_TAPP), self.ty(rhs, P_TAPP + 1)),
                    )
                } else {
                    t("<bad-tapp>")
                }
            }
            Some(T::InternedType(_)) => unreachable!(),
        }
    }

    fn ty_var_kind(&self, v: &lf::TypeVarWithKind, prec: i32) -> D {
        let name = t(self.p.id(v.var_interned_str));
        if self.has_types() {
            let k = v.kind.as_ref().map(|k| self.kind(k, 0)).unwrap_or(t("*"));
            parens_if(prec > P_BINDING, sp(sp(name, t(":")), k))
        } else {
            name
        }
    }

    fn var_type(&self, name: &str, ty: Option<&lf::Type>, prec: i32) -> D {
        match ty {
            Some(ty) if self.has_types() => parens_if(
                prec > P_BINDING,
                sp(sp(t(name.to_string()), t(":")), self.ty(ty, 0)),
            ),
            _ => t(name.to_string()),
        }
    }

    fn struct_like(&self, fields: Vec<(String, D)>, sepr: &str) -> D {
        let fs: Vec<D> = fields
            .into_iter()
            .map(|(n, d)| hang(t(format!("{n} {sepr}")), 2, d))
            .collect();
        let n = fs.len();
        let fs: Vec<D> = fs
            .into_iter()
            .enumerate()
            .map(|(i, d)| if i + 1 < n { d.append(t(";")) } else { d })
            .collect();
        t("<").append(sep(fs).nest(1)).append(t(">"))
    }

    fn record_like(&self, fields: Vec<(String, D)>, sepr: &str) -> D {
        let fs: Vec<D> = fields
            .into_iter()
            .map(|(n, d)| hang(t(format!("{n} {sepr}")), 2, d))
            .collect();
        let n = fs.len();
        let fs: Vec<D> = fs
            .into_iter()
            .enumerate()
            .map(|(i, d)| if i + 1 < n { d.append(t(";")) } else { d })
            .collect();
        t("{").append(sep(fs).nest(1)).append(t("}"))
    }

    // ---------- expressions ----------

    fn ty_arg(&self, ty: &lf::Type) -> D {
        if self.has_types() {
            t("@").append(self.ty(ty, P_HIGHEST))
        } else {
            RcDoc::nil()
        }
    }

    fn arg(&self, a: Arg) -> D {
        match a {
            Arg::Ty(ty) => self.ty_arg(ty),
            Arg::Tm(e) => self.expr(e, P_EAPP + 1),
            Arg::Doc(d) => d,
        }
    }

    fn app_doc(&self, head: D, args: Vec<Arg>, prec: i32) -> D {
        let mut xs = vec![head];
        for a in args {
            let d = self.arg(a);
            if !is_nil(&d) {
                xs.push(d.nest(2));
            }
        }
        if xs.len() == 1 {
            return xs.pop().unwrap();
        }
        parens_if(prec > P_EAPP, sep(xs))
    }

    fn kw_app(&self, kw: &str, args: Vec<Arg>, prec: i32) -> D {
        self.app_doc(t(kw.to_string()), args, prec)
    }

    fn builtin_fun(&self, b: i32, prec: i32) -> D {
        let Ok(bf) = BF::try_from(b) else {
            return t(format!("<builtin {b}>"));
        };
        let to_text = |ty: &'static str| {
            parens_if(
                prec > P_EAPP,
                sep(vec![
                    t("TO_TEXT"),
                    if self.has_types() {
                        t(format!("@{ty}"))
                    } else {
                        RcDoc::nil()
                    },
                ]),
            )
        };
        match bf {
            BF::Int64ToText => to_text("Int64"),
            BF::TimestampToText => to_text("Timestamp"),
            BF::DateToText => to_text("Date"),
            BF::PartyToText => to_text("Party"),
            BF::MulBignumeric => t("MUl_BIGNUMERIC"), // sic, matches damlc
            _ => t(bf.as_str_name().to_string()),
        }
    }

    fn builtin_lit(&self, l: &lf::BuiltinLit) -> D {
        use lf::builtin_lit::Sum as L;
        match l.sum.as_ref() {
            Some(L::Int64(n)) => t(n.to_string()),
            Some(L::NumericInternedStr(i)) => t(self.p.s(*i).to_string()),
            Some(L::TextInternedStr(i)) => t(haskell_show_text(self.p.s(*i))),
            Some(L::Timestamp(us)) => t(format_timestamp(*us)),
            Some(L::Date(d)) => t(format_date(*d as i64)),
            Some(L::RoundingMode(r)) => t(format!(
                "ROUNDING_{}",
                lf::builtin_lit::RoundingMode::try_from(*r)
                    .map(|m| m.as_str_name())
                    .unwrap_or("?")
            )),
            Some(L::FailureCategory(c)) => t(lf::builtin_lit::FailureCategory::try_from(*c)
                .map(|m| m.as_str_name())
                .unwrap_or("?")
                .to_string()),
            None => t("<no-literal>"),
        }
    }

    /// damlc wraps located expressions in `ELocation`, which breaks lambda /
    /// let / application spines; mirror that at detail level 1.
    fn breaks_spine(&self, start: &lf::Expr, cur: &lf::Expr) -> bool {
        !std::ptr::eq(start, cur) && self.has_locations() && cur.location.is_some()
    }

    pub fn expr(&self, e: &lf::Expr, prec: i32) -> D {
        let loc = e.location.as_ref();
        let e = self.p.expr(e);
        let loc = loc.or(e.location.as_ref());
        match (loc, self.has_locations()) {
            (Some(loc), true) => {
                // printed like an application `@location(..) e`
                let body = self.expr_no_loc(e, P_EAPP + 1);
                parens_if(
                    prec > P_EAPP,
                    sep(vec![
                        t("@location(").append(self.loc(loc)).append(t(")")),
                        body.nest(2),
                    ]),
                )
            }
            _ => self.expr_no_loc(e, prec),
        }
    }

    fn loc(&self, l: &lf::Location) -> D {
        let r = l.range.unwrap_or_default();
        let m = match &l.module {
            Some(m) => {
                let (p, mn) = self.p.module_ref(Some(m));
                format!("{}:", self.module_ref(&p, &mn))
            }
            None => String::new(),
        };
        t(format!(
            "{m}{}:{}-{}:{}",
            r.start_line, r.start_col, r.end_line, r.end_col
        ))
    }

    fn con_head(&self, c: Option<&lf::r#type::Con>) -> (D, Vec<lf::Type>) {
        match c {
            Some(c) => (self.tycon(c.tycon.as_ref()), c.args.clone()),
            None => (t("?"), vec![]),
        }
    }

    fn ex(&self, e: &Option<Box<lf::Expr>>, prec: i32) -> D {
        e.as_deref()
            .map(|x| self.expr(x, prec))
            .unwrap_or(t("<missing>"))
    }

    fn expr_no_loc(&self, e: &lf::Expr, prec: i32) -> D {
        use lf::expr::Sum as S;
        let Some(sum) = e.sum.as_ref() else {
            return t("<no-expr>");
        };
        match sum {
            S::VarInternedStr(v) => t(self.p.id(*v).to_string()),
            S::Val(v) => self.q(&self.p.value_ref(v)),
            S::Builtin(b) => self.builtin_fun(*b, prec),
            S::BuiltinCon(c) => t(match lf::BuiltinCon::try_from(*c) {
                Ok(lf::BuiltinCon::ConUnit) => "unit",
                Ok(lf::BuiltinCon::ConFalse) => "false",
                Ok(lf::BuiltinCon::ConTrue) => "true",
                Err(_) => "?",
            }),
            S::BuiltinLit(l) => self.builtin_lit(l),
            S::RecCon(r) => {
                let (head, targs) = self.con_head(r.tycon.as_ref());
                let mut xs = vec![head];
                xs.extend(
                    targs
                        .iter()
                        .map(|ty| self.ty_arg(ty).nest(2))
                        .filter(|d| !is_nil(d)),
                );
                let fields = r
                    .fields
                    .iter()
                    .map(|f| {
                        (
                            self.p.id(f.field_interned_str).to_string(),
                            f.expr.as_ref().map(|x| self.expr(x, 0)).unwrap_or(t("?")),
                        )
                    })
                    .collect();
                xs.push(self.record_like(fields, "=").nest(2));
                parens_if(prec > P_EAPP, sep(xs))
            }
            S::RecProj(r) => {
                let (head, targs) = self.con_head(r.tycon.as_ref());
                let head = head.append(t(format!(".{}", self.p.id(r.field_interned_str))));
                let mut args: Vec<Arg> = targs.iter().map(Arg::Ty).collect();
                if let Some(rec) = r.record.as_deref() {
                    args.push(Arg::Tm(rec));
                }
                self.app_doc(head, args, prec)
            }
            S::RecUpd(r) => {
                let (head, targs) = self.con_head(r.tycon.as_ref());
                let mut xs = vec![head];
                xs.extend(
                    targs
                        .iter()
                        .map(|ty| self.ty_arg(ty).nest(2))
                        .filter(|d| !is_nil(d)),
                );
                let upd = sep(vec![
                    self.ex(&r.record, 0),
                    t("with"),
                    hang(
                        t(format!("{} =", self.p.id(r.field_interned_str))),
                        2,
                        self.ex(&r.update, 0),
                    ),
                ]);
                xs.push(t("{").append(upd).append(t("}")).nest(2));
                parens_if(prec > P_EAPP, sep(xs))
            }
            S::VariantCon(v) => {
                let (head, targs) = self.con_head(v.tycon.as_ref());
                let head = head.append(t(format!(":{}", self.p.id(v.variant_con_interned_str))));
                let mut args: Vec<Arg> = targs.iter().map(Arg::Ty).collect();
                if let Some(a) = v.variant_arg.as_deref() {
                    args.push(Arg::Tm(a));
                }
                self.app_doc(head, args, prec)
            }
            S::EnumCon(c) => self
                .tycon(c.tycon.as_ref())
                .append(t(format!(":{}", self.p.id(c.enum_con_interned_str)))),
            S::StructCon(s) => self.struct_like(
                s.fields
                    .iter()
                    .map(|f| {
                        (
                            self.p.id(f.field_interned_str).to_string(),
                            f.expr.as_ref().map(|x| self.expr(x, 0)).unwrap_or(t("?")),
                        )
                    })
                    .collect(),
                "=",
            ),
            S::StructProj(s) => self
                .ex(&s.r#struct, P_HIGHEST)
                .append(t(format!(".{}", self.p.id(s.field_interned_str)))),
            S::StructUpd(s) => {
                let upd = sep(vec![
                    self.ex(&s.r#struct, 0),
                    t("with"),
                    hang(
                        t(format!("{} =", self.p.id(s.field_interned_str))),
                        2,
                        self.ex(&s.update, 0),
                    ),
                ]);
                t("<").append(upd).append(t(">"))
            }
            S::App(_) | S::TyApp(_) => {
                // Flatten the application spine: f @t1 a1 a2 ...
                let mut args_rev: Vec<Vec<Arg>> = Vec::new();
                let mut cur = e;
                loop {
                    if self.breaks_spine(e, cur) {
                        break;
                    }
                    match self.p.expr(cur).sum.as_ref() {
                        Some(S::App(a)) if a.fun.is_some() => {
                            args_rev.push(a.args.iter().map(Arg::Tm).collect());
                            cur = a.fun.as_deref().unwrap();
                        }
                        Some(S::TyApp(a)) if a.expr.is_some() => {
                            args_rev.push(a.types.iter().map(Arg::Ty).collect());
                            cur = a.expr.as_deref().unwrap();
                        }
                        _ => break,
                    }
                }
                let head = self.expr(cur, P_EAPP);
                let args = args_rev.into_iter().rev().flatten().collect();
                self.app_doc(head, args, prec)
            }
            S::Abs(_) => {
                let mut binders = Vec::new();
                let mut cur = e;
                while let (false, Some(S::Abs(a))) =
                    (self.breaks_spine(e, cur), self.p.expr(cur).sum.as_ref())
                {
                    for p in &a.param {
                        binders.push(self.var_type(
                            &self.p.id(p.var_interned_str),
                            p.r#type.as_ref(),
                            P_PARAM,
                        ));
                    }
                    match a.body.as_deref() {
                        Some(b) => cur = b,
                        None => break,
                    }
                }
                parens_if(
                    prec > P_ELAM,
                    hang(
                        t("\\").append(hsep(binders)).append(t(".")),
                        2,
                        self.expr(cur, P_ELAM),
                    ),
                )
            }
            S::TyAbs(_) => {
                let mut binders = Vec::new();
                let mut cur = e;
                while let (false, Some(S::TyAbs(a))) =
                    (self.breaks_spine(e, cur), self.p.expr(cur).sum.as_ref())
                {
                    binders.extend(a.param.iter().map(|v| self.ty_var_kind(v, P_PARAM)));
                    match a.body.as_deref() {
                        Some(b) => cur = b,
                        None => break,
                    }
                }
                if self.has_types() {
                    parens_if(
                        prec > P_ELAM,
                        hang(
                            t("/\\").append(hsep(binders)).append(t(".")),
                            2,
                            self.expr(cur, P_ELAM),
                        ),
                    )
                } else {
                    self.expr(cur, prec)
                }
            }
            S::Case(c) => {
                let alts: Vec<D> = c.alts.iter().map(|a| self.case_alt(a)).collect();
                parens_if(
                    prec > P_EAPP,
                    above(
                        sp(sp(t("case"), self.ex(&c.scrut, 0)), t("of")),
                        2,
                        vcat(alts),
                    ),
                )
            }
            S::Let(_) => {
                let mut binds = Vec::new();
                let mut cur = e;
                while let (false, Some(S::Let(b))) =
                    (self.breaks_spine(e, cur), self.p.expr(cur).sum.as_ref())
                {
                    binds.extend(b.bindings.iter().map(|b| self.binding(b)));
                    match b.body.as_deref() {
                        Some(x) => cur = x,
                        None => break,
                    }
                }
                parens_if(
                    prec > P_ELAM,
                    vcat(vec![
                        t("let ").append(vcat(binds).nest(4)),
                        t("in ").append(self.expr(cur, 0)),
                    ]),
                )
            }
            S::Nil(n) => self.kw_app("nil", n.r#type.iter().map(Arg::Ty).collect(), prec),
            S::Cons(c) => {
                // proto: cons with several heads; damlc: nested binary cons.
                self.cons_chain(c.r#type.as_ref(), &c.front, c.tail.as_deref(), prec)
            }
            S::Update(u) => self.update(u, prec),
            S::OptionalNone(n) => self.kw_app("none", n.r#type.iter().map(Arg::Ty).collect(), prec),
            S::OptionalSome(s) => {
                let mut a: Vec<Arg> = s.r#type.iter().map(Arg::Ty).collect();
                a.extend(s.value.as_deref().map(Arg::Tm));
                self.kw_app("some", a, prec)
            }
            S::ToAny(x) => self.kw_app("to_any", ty_tm(x.r#type.as_ref(), x.expr.as_deref()), prec),
            S::FromAny(x) => self.kw_app(
                "from_any",
                ty_tm(x.r#type.as_ref(), x.expr.as_deref()),
                prec,
            ),
            S::TypeRep(ty) => self.kw_app("type_rep", vec![Arg::Ty(ty)], prec),
            S::ToAnyException(x) => self.kw_app(
                "to_any_exception",
                ty_tm(x.r#type.as_ref(), x.expr.as_deref()),
                prec,
            ),
            S::FromAnyException(x) => self.kw_app(
                "from_any_exception",
                ty_tm(x.r#type.as_ref(), x.expr.as_deref()),
                prec,
            ),
            S::Throw(x) => {
                let mut a: Vec<Arg> = x.return_type.iter().map(Arg::Ty).collect();
                a.extend(x.exception_type.iter().map(Arg::Ty));
                a.extend(x.exception_expr.as_deref().map(Arg::Tm));
                self.kw_app("throw", a, prec)
            }
            S::ToInterface(x) => self.kw_app(
                "to_interface",
                vec![
                    self.tc_arg(x.interface_type.as_ref()),
                    self.tc_arg(x.template_type.as_ref()),
                    tm(&x.template_expr),
                ],
                prec,
            ),
            S::FromInterface(x) => self.kw_app(
                "from_interface",
                vec![
                    self.tc_arg(x.interface_type.as_ref()),
                    self.tc_arg(x.template_type.as_ref()),
                    tm(&x.interface_expr),
                ],
                prec,
            ),
            S::UnsafeFromInterface(x) => self.kw_app(
                "unsafe_from_interface",
                vec![
                    self.tc_arg(x.interface_type.as_ref()),
                    self.tc_arg(x.template_type.as_ref()),
                    tm(&x.contract_id_expr),
                    tm(&x.interface_expr),
                ],
                prec,
            ),
            S::CallInterface(x) => self.kw_app(
                "call_interface",
                vec![
                    self.tc_arg(x.interface_type.as_ref()),
                    Arg::Doc(t(self.p.id(x.method_interned_name).to_string())),
                    tm(&x.interface_expr),
                ],
                prec,
            ),
            S::ToRequiredInterface(x) => self.kw_app(
                "to_required_interface",
                vec![
                    self.tc_arg(x.required_interface.as_ref()),
                    self.tc_arg(x.requiring_interface.as_ref()),
                    tm(&x.expr),
                ],
                prec,
            ),
            S::FromRequiredInterface(x) => self.kw_app(
                "from_required_interface",
                vec![
                    self.tc_arg(x.required_interface.as_ref()),
                    self.tc_arg(x.requiring_interface.as_ref()),
                    tm(&x.expr),
                ],
                prec,
            ),
            S::UnsafeFromRequiredInterface(x) => self.kw_app(
                "unsafe_from_required_interface",
                vec![
                    self.tc_arg(x.required_interface.as_ref()),
                    self.tc_arg(x.requiring_interface.as_ref()),
                    tm(&x.contract_id_expr),
                    tm(&x.interface_expr),
                ],
                prec,
            ),
            S::InterfaceTemplateTypeRep(x) => self.kw_app(
                "interface_template_type_rep",
                vec![self.tc_arg(x.interface.as_ref()), tm(&x.expr)],
                prec,
            ),
            S::SignatoryInterface(x) => self.kw_app(
                "signatory_interface",
                vec![self.tc_arg(x.interface.as_ref()), tm(&x.expr)],
                prec,
            ),
            S::ObserverInterface(x) => self.kw_app(
                "observer_interface",
                vec![self.tc_arg(x.interface.as_ref()), tm(&x.expr)],
                prec,
            ),
            S::ViewInterface(x) => self.kw_app(
                "view",
                vec![self.tc_arg(x.interface.as_ref()), tm(&x.expr)],
                prec,
            ),
            S::ChoiceController(x) => self.kw_app(
                "choice_controller",
                vec![
                    self.tc_arg(x.template.as_ref()),
                    Arg::Doc(t(self.p.id(x.choice_interned_str).to_string())),
                    tm(&x.contract_expr),
                    tm(&x.choice_arg_expr),
                ],
                prec,
            ),
            S::ChoiceObserver(x) => self.kw_app(
                "choice_observer",
                vec![
                    self.tc_arg(x.template.as_ref()),
                    Arg::Doc(t(self.p.id(x.choice_interned_str).to_string())),
                    tm(&x.contract_expr),
                    tm(&x.choice_arg_expr),
                ],
                prec,
            ),
            S::Experimental(x) => t(format!("${}", x.name)),
            S::InternedExpr(_) => unreachable!(),
        }
    }

    fn cons_chain(
        &self,
        ty: Option<&lf::Type>,
        front: &[lf::Expr],
        tail: Option<&lf::Expr>,
        prec: i32,
    ) -> D {
        match front.split_first() {
            None => tail.map(|x| self.expr(x, prec)).unwrap_or(t("?")),
            Some((h, rest)) => {
                let rest_doc = self.cons_chain(ty, rest, tail, P_EAPP + 1);
                let mut a: Vec<Arg> = ty.iter().map(|x| Arg::Ty(x)).collect();
                a.push(Arg::Tm(h));
                a.push(Arg::Doc(rest_doc));
                self.kw_app("cons", a, prec)
            }
        }
    }

    fn tc_arg(&self, c: Option<&lf::TypeConId>) -> Arg<'static> {
        if self.has_types() {
            Arg::Doc(t("@").append(self.tycon(c)))
        } else {
            Arg::Doc(RcDoc::nil())
        }
    }

    fn binding(&self, b: &lf::Binding) -> D {
        let binder = match &b.binder {
            Some(v) => self.var_type(&self.p.id(v.var_interned_str), v.r#type.as_ref(), P_BINDING),
            None => t("?"),
        };
        hang(
            sp(binder, t("=")),
            2,
            b.bound.as_ref().map(|x| self.expr(x, 0)).unwrap_or(t("?")),
        )
    }

    fn case_alt(&self, a: &lf::CaseAlt) -> D {
        use lf::case_alt::Sum as A;
        let pat = match a.sum.as_ref() {
            Some(A::Default(_)) | None => t("default"),
            Some(A::Variant(v)) => self.tycon(v.con.as_ref()).append(t(format!(
                ":{} {}",
                self.p.id(v.variant_interned_str),
                self.p.id(v.binder_interned_str)
            ))),
            Some(A::Enum(v)) => self
                .tycon(v.con.as_ref())
                .append(t(format!(":{}", self.p.id(v.constructor_interned_str)))),
            Some(A::BuiltinCon(c)) => t(match lf::BuiltinCon::try_from(*c) {
                Ok(lf::BuiltinCon::ConUnit) => "unit",
                Ok(lf::BuiltinCon::ConFalse) => "false",
                Ok(lf::BuiltinCon::ConTrue) => "true",
                Err(_) => "?",
            }),
            Some(A::Nil(_)) => t("nil"),
            Some(A::Cons(c)) => t(format!(
                "cons {} {}",
                self.p.id(c.var_head_interned_str),
                self.p.id(c.var_tail_interned_str)
            )),
            Some(A::OptionalNone(_)) => t("none"),
            Some(A::OptionalSome(s)) => t(format!("some {}", self.p.id(s.var_body_interned_str))),
        };
        hang(
            sp(pat, t("->")),
            2,
            a.body.as_ref().map(|x| self.expr(x, 0)).unwrap_or(t("?")),
        )
    }

    fn update(&self, u: &lf::Update, prec: i32) -> D {
        use lf::update::Sum as U;
        let Some(sum) = u.sum.as_ref() else {
            return t("<no-update>");
        };
        let choice = |i: i32| Arg::Doc(t(self.p.id(i).to_string()));
        match sum {
            U::Pure(p) => self.kw_app("upure", ty_tm(p.r#type.as_ref(), p.expr.as_deref()), prec),
            U::Block(b) => {
                // damlc merges directly nested binds into one `ubind`.
                let mut binds: Vec<D> = b.bindings.iter().map(|x| self.binding(x)).collect();
                let mut body = b.body.as_deref();
                while let Some(e) = body {
                    if self.has_locations() && e.location.is_some() {
                        break;
                    }
                    match self.p.expr(e).sum.as_ref() {
                        Some(lf::expr::Sum::Update(u2)) => match u2.sum.as_ref() {
                            Some(U::Block(b2)) => {
                                binds.extend(b2.bindings.iter().map(|x| self.binding(x)));
                                body = b2.body.as_deref();
                            }
                            _ => break,
                        },
                        _ => break,
                    }
                }
                parens_if(
                    prec > P_ELAM,
                    vcat(vec![
                        t("ubind ").append(vcat(binds).nest(6)),
                        t("in ").append(body.map(|x| self.expr(x, 0)).unwrap_or(t("<missing>"))),
                    ]),
                )
            }
            U::Create(c) => self.kw_app(
                "create",
                vec![self.tc_arg(c.template.as_ref()), tm(&c.expr)],
                prec,
            ),
            U::CreateInterface(c) => self.kw_app(
                "create_interface",
                vec![self.tc_arg(c.interface.as_ref()), tm(&c.expr)],
                prec,
            ),
            U::Exercise(x) => self.kw_app(
                "exercise",
                vec![
                    self.tc_arg(x.template.as_ref()),
                    choice(x.choice_interned_str),
                    tm(&x.cid),
                    tm(&x.arg),
                ],
                prec,
            ),
            U::ExerciseInterface(x) => {
                let kw = if x.guard.is_some() {
                    "exercise_interface_guarded"
                } else {
                    "exercise_interface"
                };
                let mut a = vec![
                    self.tc_arg(x.interface.as_ref()),
                    choice(x.choice_interned_str),
                    tm(&x.cid),
                    tm(&x.arg),
                ];
                if x.guard.is_some() {
                    a.push(tm(&x.guard));
                }
                self.kw_app(kw, a, prec)
            }
            U::ExerciseByKey(x) => self.kw_app(
                "exercise_by_key",
                vec![
                    self.tc_arg(x.template.as_ref()),
                    choice(x.choice_interned_str),
                    tm(&x.key),
                    tm(&x.arg),
                ],
                prec,
            ),
            U::Fetch(x) => self.kw_app(
                "fetch",
                vec![self.tc_arg(x.template.as_ref()), tm(&x.cid)],
                prec,
            ),
            U::FetchInterface(x) => self.kw_app(
                "fetch_interface",
                vec![self.tc_arg(x.interface.as_ref()), tm(&x.cid)],
                prec,
            ),
            U::UnpackTemplate(x) => self.kw_app(
                "unpack_template",
                vec![self.tc_arg(x.template.as_ref()), tm(&x.cid)],
                prec,
            ),
            U::UnpackInterface(x) => self.kw_app(
                "unpack_interface",
                vec![self.tc_arg(x.interface.as_ref()), tm(&x.cid)],
                prec,
            ),
            U::GetTime(_) => t("get_time"),
            U::LedgerTimeLt(x) => self.kw_app("ledger_time_lt", vec![Arg::Tm(x)], prec),
            U::EmbedExpr(x) => self.kw_app(
                "uembed_expr",
                ty_tm(x.r#type.as_ref(), x.body.as_deref()),
                prec,
            ),
            U::FetchByKey(x) => self.kw_app(
                "ufetch_by_key",
                vec![self.tc_arg(x.template.as_ref())],
                prec,
            ),
            U::QueryNByKey(x) => self.kw_app(
                "ulookup_n_by_key",
                vec![self.tc_arg(x.template.as_ref())],
                prec,
            ),
            U::TryCatch(x) => hsep(vec![
                t("try"),
                x.return_type
                    .as_ref()
                    .map(|ty| self.ty_arg(ty))
                    .unwrap_or(RcDoc::nil()),
                self.ex(&x.try_expr, P_EAPP + 1),
                t("catch"),
                t(self.p.id(x.var_interned_str).to_string()),
                t("."),
                self.ex(&x.catch_expr, P_EAPP + 1),
            ]),
        }
    }

    // ---------- definitions ----------

    fn with_loc(&self, l: Option<&lf::Location>, d: D) -> D {
        match l {
            Some(l) if self.has_locations() => {
                vcat(vec![t("@location(").append(self.loc(l)).append(t(")")), d])
            }
            _ => d,
        }
    }

    fn opt_expr(&self, e: Option<&lf::Expr>) -> D {
        // damlc's Haskell AST models optional fields as Maybe and prints them
        // with the generic Maybe instance.
        match e {
            Some(e) => self.expr(e, 0),
            None => t("Nothing"),
        }
    }

    /// Optional choice fields are `Maybe Expr` in damlc's AST and print as
    /// `Just (...)` / `Nothing`.
    fn maybe_expr(&self, e: Option<&lf::Expr>) -> D {
        match e {
            Some(e) => t("Just ").append(self.expr(e, P_EAPP + 1)),
            None => t("Nothing"),
        }
    }

    fn data_type(&self, d: &lf::DefDataType) -> D {
        use lf::def_data_type::DataCons as DC;
        let name = self.p.dname(d.name_interned_dname);
        let params: Vec<D> = d
            .params
            .iter()
            .map(|v| self.ty_var_kind(v, P_PARAM))
            .collect();
        let lhs = hsep(
            [
                if d.serializable {
                    t("@serializable")
                } else {
                    RcDoc::nil()
                },
                t(name.clone()),
            ]
            .into_iter()
            .chain(params)
            .chain([t("=")])
            .collect(),
        );
        let fields = |fs: &[lf::FieldWithType]| -> Vec<(String, D)> {
            fs.iter()
                .map(|f| {
                    (
                        self.p.id(f.field_interned_str).to_string(),
                        f.r#type.as_ref().map(|x| self.ty(x, 0)).unwrap_or(t("?")),
                    )
                })
                .collect()
        };
        let body = match d.data_cons.as_ref() {
            Some(DC::Record(r)) => hang(
                sp(t("record"), lhs),
                2,
                self.record_like(fields(&r.fields), ":"),
            ),
            Some(DC::Variant(v)) => above(
                sp(t("variant"), lhs),
                2,
                vcat(
                    v.fields
                        .iter()
                        .map(|f| {
                            t(format!("| {} ", self.p.id(f.field_interned_str))).append(
                                f.r#type
                                    .as_ref()
                                    .map(|x| self.ty(x, P_HIGHEST))
                                    .unwrap_or(t("?")),
                            )
                        })
                        .collect(),
                ),
            ),
            Some(DC::Enum(en)) => above(
                sp(t("enum"), lhs),
                2,
                vcat(
                    en.constructors_interned_str
                        .iter()
                        .map(|c| t(format!("| {}", self.p.id(*c))))
                        .collect(),
                ),
            ),
            Some(DC::Interface(_)) => t(format!("interface {name}")),
            None => t(format!("<data {name}>")),
        };
        self.with_loc(d.location.as_ref(), body)
    }

    fn value(&self, v: &lf::DefValue) -> D {
        let nt = v.name_with_type.as_ref();
        let name = nt
            .map(|n| self.p.dname(n.name_interned_dname))
            .unwrap_or_default();
        let binder = self.var_type(&name, nt.and_then(|n| n.r#type.as_ref()), P_BINDING);
        let d = hang(
            sp(sp(t("def"), binder), t("=")),
            2,
            v.expr.as_ref().map(|x| self.expr(x, 0)).unwrap_or(t("?")),
        );
        self.with_loc(v.location.as_ref(), d)
    }

    fn choice(&self, module: &str, tpl: &str, c: &lf::TemplateChoice) -> D {
        let self_ty = if self.has_types() {
            t(format!("(ContractId {module}:{tpl})"))
        } else {
            RcDoc::nil()
        };
        let self_b = if self.has_types() {
            t(format!("({} : ", self.p.id(c.self_binder_interned_str)))
                .append(t(format!("ContractId {module}:{tpl})")))
        } else {
            t(self.p.id(c.self_binder_interned_str).to_string())
        };
        let _ = self_ty;
        let arg_b = match &c.arg_binder {
            Some(a) => self.var_type(&self.p.id(a.var_interned_str), a.r#type.as_ref(), P_PARAM),
            None => t("?"),
        };
        let ret = if self.has_types() {
            c.ret_type
                .as_ref()
                .map(|r| sp(t(":"), self.ty(r, 0)))
                .unwrap_or(RcDoc::nil())
        } else {
            RcDoc::nil()
        };
        let head = hsep(vec![
            t(if c.consuming {
                "consuming"
            } else {
                "non-consuming"
            }),
            t("choice"),
            t(self.p.id(c.name_interned_str).to_string()),
            self_b,
            arg_b,
            ret,
        ]);
        let d = vcat(vec![
            head,
            t("  controller ").append(self.opt_expr(c.controllers.as_ref()).nest(4)),
            t("  observer ").append(self.maybe_expr(c.observers.as_ref()).nest(4)),
            t("  authority ").append(self.maybe_expr(c.authorizers.as_ref()).nest(4)),
            t("  do ").append(self.opt_expr(c.update.as_ref()).nest(4)),
        ]);
        self.with_loc(c.location.as_ref(), d)
    }

    fn template(&self, module: &str, tp: &lf::DefTemplate) -> D {
        let name = self.p.dname(tp.tycon_interned_dname);
        let mut body = vec![
            t("signatory ").append(self.opt_expr(tp.signatories.as_ref()).nest(2)),
            t("observer ").append(self.opt_expr(tp.observers.as_ref()).nest(2)),
            t("ensure ").append(match &tp.precond {
                Some(p) => self.expr(p, 0),
                None => t("true"),
            }),
        ];
        for imp in &tp.implements {
            let head = hsep(vec![
                t("interface instance"),
                self.tycon(imp.interface.as_ref()),
                t("for"),
                t(format!("{module}:{name}")),
            ]);
            let methods: Vec<D> = imp
                .body
                .iter()
                .flat_map(|b| b.methods.iter())
                .map(|m| {
                    sp(
                        t(format!("{} =", self.p.id(m.method_interned_name))),
                        m.value.as_ref().map(|x| self.expr(x, 0)).unwrap_or(t("?")),
                    )
                })
                .collect();
            body.push(self.with_loc(imp.location.as_ref(), hang(head, 2, vcat(methods))));
        }
        if let Some(k) = &tp.key {
            body.push(vcat(vec![
                sp(
                    t("key"),
                    if self.has_types() {
                        k.r#type
                            .as_ref()
                            .map(|x| self.ty(x, 0))
                            .unwrap_or(RcDoc::nil())
                    } else {
                        RcDoc::nil()
                    },
                ),
                t("  body ").append(self.opt_expr(k.key_expr.as_ref())),
                t("  maintainers ").append(self.opt_expr(k.maintainers.as_ref())),
            ]));
        }
        for c in &tp.choices {
            body.push(self.choice(module, &name, c));
        }
        let d = above(
            t(format!(
                "template {name} {} where",
                self.p.id(tp.param_interned_str)
            )),
            2,
            vcat(body),
        );
        self.with_loc(tp.location.as_ref(), d)
    }

    fn interface(&self, module: &str, i: &lf::DefInterface) -> D {
        let name = self.p.dname(i.tycon_interned_dname);
        let requires = if i.requires.is_empty() {
            RcDoc::nil()
        } else {
            sp(
                t("requires"),
                RcDoc::intersperse(i.requires.iter().map(|r| self.tycon(Some(r))), t(", ")),
            )
        };
        let head = hsep(vec![
            t("interface"),
            t(name.clone()),
            t(self.p.id(i.param_interned_str).to_string()),
            requires,
            t("where"),
        ]);
        let mut body = vec![sp(
            t("viewtype"),
            i.view.as_ref().map(|v| self.ty(v, 0)).unwrap_or(t("?")),
        )];
        for m in &i.methods {
            body.push(self.with_loc(
                m.location.as_ref(),
                sp(
                    t("method"),
                    self.var_type(&self.p.id(m.method_interned_name), m.r#type.as_ref(), 0),
                ),
            ));
        }
        for c in &i.choices {
            body.push(self.choice(module, &name, c));
        }
        self.with_loc(i.location.as_ref(), hang(head, 2, vcat(body)))
    }

    pub fn module(&self, m: &lf::Module) -> D {
        let name = self.p.dname(m.name_interned_dname);
        let mut xs = vec![t(format!("module {name} where"))];
        xs.extend(m.data_types.iter().map(|d| self.data_type(d)));
        for s in &m.synonyms {
            let lhs = hsep(
                std::iter::once(t(self.p.dname(s.name_interned_dname)))
                    .chain(s.params.iter().map(|v| self.ty_var_kind(v, P_PARAM)))
                    .chain([t("=")])
                    .collect(),
            );
            xs.push(self.with_loc(
                s.location.as_ref(),
                above(
                    sp(t("synonym"), lhs),
                    2,
                    s.r#type.as_ref().map(|x| self.ty(x, 0)).unwrap_or(t("?")),
                ),
            ));
        }
        xs.extend(m.values.iter().map(|v| self.value(v)));
        xs.extend(m.templates.iter().map(|tp| self.template(&name, tp)));
        for ex in &m.exceptions {
            xs.push(self.with_loc(
                ex.location.as_ref(),
                above(
                    t(format!(
                        "exception {} where",
                        self.p.dname(ex.name_interned_dname)
                    )),
                    2,
                    t("message ").append(self.opt_expr(ex.message.as_ref())),
                ),
            ));
        }
        xs.extend(m.interfaces.iter().map(|i| self.interface(&name, i)));
        vcat(xs)
    }

    pub fn package(&self) -> D {
        let p = self.p;
        let meta = match p.upgrades() {
            Some(u) => format!("{}-{}-[upgrades={u}]", p.name(), p.version()),
            None => format!("{}-{}", p.name(), p.version()),
        };
        let imports = match &p.pkg.imports_sum {
            // damlc models this as `Either NoPkgImportsReasons (Set PackageId)`.
            Some(lf::package::ImportsSum::PackageImports(i)) => {
                let mut ids = i.imported_packages.clone();
                ids.sort();
                format!("Right {{{}}}", ids.join(","))
            }
            Some(lf::package::ImportsSum::NoImportedPackagesReason(r)) => format!("Left [{r}]"),
            None => "<not recorded (LF < 2.3)>".into(),
        };
        let mut xs = vec![
            t(format!("package {}", p.id)),
            t(format!("daml-lf {}", p.lf_version())),
            t(format!("metadata {meta}")),
            t(format!("imports {imports}")),
        ];
        for m in &p.pkg.modules {
            xs.push(t(""));
            xs.push(self.module(m));
        }
        vcat(xs)
    }

    pub fn render(d: D, width: usize) -> String {
        let mut out = Vec::new();
        d.render(width, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }
}

fn tm(e: &Option<Box<lf::Expr>>) -> Arg<'_> {
    match e {
        Some(x) => Arg::Tm(x),
        None => Arg::Doc(t("<missing>")),
    }
}

fn ty_tm<'a>(ty: Option<&'a lf::Type>, e: Option<&'a lf::Expr>) -> Vec<Arg<'a>> {
    let mut v: Vec<Arg> = ty.into_iter().map(Arg::Ty).collect();
    v.extend(e.map(Arg::Tm));
    v
}

/// Haskell's `show` on Text: double quotes, escapes.
pub fn haskell_show_text(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => out.push_str(&format!("\\{}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    // Howard Hinnant's algorithm.
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn format_date(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

fn format_timestamp(us: i64) -> String {
    let secs = us.div_euclid(1_000_000);
    let frac = us.rem_euclid(1_000_000);
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let mut s = format!(
        "{}T{:02}:{:02}:{:02}",
        format_date(days),
        sod / 3600,
        (sod / 60) % 60,
        sod % 60
    );
    if frac != 0 {
        s.push_str(format!(".{frac:06}").trim_end_matches('0'));
    }
    s.push('Z');
    s
}
