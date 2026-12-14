//! `lfaudit quint`: derive a Quint state machine from the compiled Daml-LF
//! in a DAR.
//!
//! The ledger is modelled as one map per template, from contract id (an
//! int) to the contract payload. Every top-level `create` and every choice
//! of every template becomes a Quint action. Choice bodies are not
//! translated statement by statement: a small symbolic evaluator runs the
//! compiled Daml-LF (following calls into the lifted `$$sc_...` helpers and
//! into daml-stdlib, which damlc compiles into the DAR) with the choice
//! argument and the contract left as symbolic Quint expressions. What comes
//! out is, for each path through the choice, a list of guards (controller
//! and signatory authorization, `ensure`, `assert`, contract activeness) and
//! the final contract maps. Paths that end in an exception are dropped
//! (the transaction would be rejected).
//!
//! Anything the evaluator cannot follow (interfaces, keys, time, exceptions
//! that are caught, text manipulation, ...) makes that action "not
//! translated"; it is listed as a comment in the generated module, never
//! silently approximated.

use crate::archive::LoadedPackage;
use crate::audit::World;
use crate::proto::daml_lf_2::{self as lf, BuiltinFunction as BF};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;

type P<'a> = &'a LoadedPackage;
type Key = (String, String, String);

// ---------------------------------------------------------------- values

#[derive(Clone)]
enum V<'a> {
    /// A symbolic value, as a Quint expression.
    Q(String),
    Int(i128),
    Text(String),
    Bool(bool),
    Unit,
    Rec(Rc<Vec<(String, Th<'a>)>>),
    Variant(String, Th<'a>),
    Enum(String),
    Nil,
    Cons(Th<'a>, Th<'a>),
    None_,
    Some_(Th<'a>),
    Clo(Rc<Clo<'a>>),
    Prim(BF, Rc<Vec<Th<'a>>>),
    /// An update (not yet run) and the environment it closes over.
    Upd(P<'a>, Env<'a>, &'a lf::Update),
    /// `if cond then a else b` on a symbolic condition.
    Ite(String, Th<'a>, Th<'a>),
    /// Evaluation raised an exception: the transaction is rejected.
    #[allow(dead_code)]
    Fail(String),
    /// The evaluator does not model this.
    Opaque(String),
}

struct Clo<'a> {
    p: P<'a>,
    env: Env<'a>,
    params: Vec<String>,
    body: &'a lf::Expr,
}

enum TS<'a> {
    Todo(P<'a>, Env<'a>, &'a lf::Expr),
    Busy,
    Done(V<'a>),
}

#[derive(Clone)]
struct Th<'a>(Rc<RefCell<TS<'a>>>);

impl<'a> Th<'a> {
    fn done(v: V<'a>) -> Self {
        Th(Rc::new(RefCell::new(TS::Done(v))))
    }
    fn todo(p: P<'a>, env: &Env<'a>, e: &'a lf::Expr) -> Self {
        Th(Rc::new(RefCell::new(TS::Todo(p, env.clone(), e))))
    }
}

struct EnvNode<'a> {
    name: String,
    val: Th<'a>,
    next: Env<'a>,
}
type Env<'a> = Option<Rc<EnvNode<'a>>>;

fn extend<'a>(env: &Env<'a>, name: String, val: Th<'a>) -> Env<'a> {
    Some(Rc::new(EnvNode {
        name,
        val,
        next: env.clone(),
    }))
}

fn lookup<'a>(mut env: &Env<'a>, name: &str) -> Option<Th<'a>> {
    while let Some(n) = env {
        if n.name == name {
            return Some(n.val.clone());
        }
        env = &n.next;
    }
    None
}

fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// A plain (non-record) value as a Quint expression.
fn atom(v: &V) -> Option<String> {
    Some(match v {
        V::Q(s) => s.clone(),
        V::Int(n) => n.to_string(),
        V::Text(s) => quote(s),
        V::Bool(b) => b.to_string(),
        _ => return None,
    })
}

fn arity(b: BF) -> Option<usize> {
    Some(match b {
        BF::Error | BF::TextToParty => 1,
        BF::Trace
        | BF::Equal
        | BF::Less
        | BF::LessEq
        | BF::Greater
        | BF::GreaterEq
        | BF::AddInt64
        | BF::SubInt64
        | BF::MulInt64
        | BF::AddNumeric
        | BF::SubNumeric
        | BF::AppendText => 2,
        _ => return None,
    })
}

// ------------------------------------------------------------ evaluator

struct Ev<'w, 'a> {
    w: &'w World<'a>,
    fuel: Cell<u64>,
    globals: RefCell<HashMap<Key, Th<'a>>>,
}

impl<'w, 'a> Ev<'w, 'a> {
    fn force(&self, t: &Th<'a>) -> V<'a> {
        let st = std::mem::replace(&mut *t.0.borrow_mut(), TS::Busy);
        match st {
            TS::Done(v) => {
                *t.0.borrow_mut() = TS::Done(v.clone());
                v
            }
            TS::Busy => V::Opaque("recursive value".into()),
            TS::Todo(p, env, e) => {
                let v = self.eval(p, &env, e);
                *t.0.borrow_mut() = TS::Done(v.clone());
                v
            }
        }
    }

    fn global(&self, p: P<'a>, v: &'a lf::ValueId) -> V<'a> {
        let key = p.value_ref(v).absolute(&p.id);
        let th = {
            let mut g = self.globals.borrow_mut();
            match g.get(&key) {
                Some(t) => t.clone(),
                None => match self.w.value(p, v) {
                    Some((vp, def)) => match def.expr.as_ref() {
                        Some(e) => {
                            let t = Th::todo(vp, &None, e);
                            g.insert(key.clone(), t.clone());
                            t
                        }
                        None => return V::Opaque(format!("{}:{} has no body", key.1, key.2)),
                    },
                    None => return V::Opaque(format!("{}:{} not in the DAR", key.1, key.2)),
                },
            }
        };
        self.force(&th)
    }

    fn eval(&self, p: P<'a>, env: &Env<'a>, e: &'a lf::Expr) -> V<'a> {
        use lf::expr::Sum as S;
        let f = self.fuel.get();
        if f == 0 {
            return V::Opaque("evaluation budget exhausted".into());
        }
        self.fuel.set(f - 1);
        let e = p.expr(e);
        let Some(sum) = e.sum.as_ref() else {
            return V::Opaque("empty expression".into());
        };
        let th = |x: &'a Option<Box<lf::Expr>>| match x {
            Some(x) => Th::todo(p, env, x),
            None => Th::done(V::Opaque("missing expression".into())),
        };
        let ev = |x: &'a Option<Box<lf::Expr>>| match x {
            Some(x) => self.eval(p, env, x),
            None => V::Opaque("missing expression".into()),
        };
        match sum {
            S::VarInternedStr(i) => {
                let n = p.id(*i);
                match lookup(env, &n) {
                    Some(t) => self.force(&t),
                    None => V::Opaque(format!("free variable {n}")),
                }
            }
            S::Val(v) => self.global(p, v),
            S::Builtin(b) => match BF::try_from(*b) {
                Ok(bf) => V::Prim(bf, Rc::new(vec![])),
                Err(_) => V::Opaque("unknown builtin".into()),
            },
            S::BuiltinCon(c) => match lf::BuiltinCon::try_from(*c) {
                Ok(lf::BuiltinCon::ConTrue) => V::Bool(true),
                Ok(lf::BuiltinCon::ConFalse) => V::Bool(false),
                _ => V::Unit,
            },
            S::BuiltinLit(l) => {
                use lf::builtin_lit::Sum as L;
                match l.sum.as_ref() {
                    Some(L::Int64(n)) => V::Int(*n as i128),
                    Some(L::TextInternedStr(i)) => V::Text(p.s(*i).to_string()),
                    Some(L::NumericInternedStr(i)) => {
                        let s = p.s(*i);
                        let (int, frac) = s.split_once('.').unwrap_or((s, ""));
                        match int.parse::<i128>() {
                            Ok(n) if frac.chars().all(|c| c == '0') => V::Int(n),
                            _ => V::Opaque(format!("fractional numeric literal {s}")),
                        }
                    }
                    _ => V::Opaque("time/date literal".into()),
                }
            }
            S::RecCon(r) => V::Rec(Rc::new(
                r.fields
                    .iter()
                    .map(|f| (p.id(f.field_interned_str), self.field_th(p, env, f)))
                    .collect(),
            )),
            S::StructCon(s) => V::Rec(Rc::new(
                s.fields
                    .iter()
                    .map(|f| (p.id(f.field_interned_str), self.field_th(p, env, f)))
                    .collect(),
            )),
            S::RecProj(r) => self.proj(ev(&r.record), &p.id(r.field_interned_str)),
            S::StructProj(s) => self.proj(ev(&s.r#struct), &p.id(s.field_interned_str)),
            S::RecUpd(r) => {
                self.set_field(ev(&r.record), &p.id(r.field_interned_str), th(&r.update))
            }
            S::StructUpd(s) => {
                self.set_field(ev(&s.r#struct), &p.id(s.field_interned_str), th(&s.update))
            }
            S::VariantCon(v) => V::Variant(p.id(v.variant_con_interned_str), th(&v.variant_arg)),
            S::EnumCon(x) => V::Enum(p.id(x.enum_con_interned_str)),
            S::App(a) => {
                let f = ev(&a.fun);
                let args = a.args.iter().map(|x| Th::todo(p, env, x)).collect();
                self.apply(f, args)
            }
            S::TyApp(a) => ev(&a.expr),
            S::TyAbs(a) => ev(&a.body),
            S::Abs(a) => match a.body.as_deref() {
                Some(body) => V::Clo(Rc::new(Clo {
                    p,
                    env: env.clone(),
                    params: a.param.iter().map(|x| p.id(x.var_interned_str)).collect(),
                    body,
                })),
                None => V::Opaque("lambda without body".into()),
            },
            S::Case(c) => {
                let s = ev(&c.scrut);
                self.case(p, env, s, &c.alts)
            }
            S::Let(b) => {
                let mut env = env.clone();
                for x in &b.bindings {
                    let name = x
                        .binder
                        .as_ref()
                        .map(|b| p.id(b.var_interned_str))
                        .unwrap_or_default();
                    let t = match x.bound.as_ref() {
                        Some(e) => Th::todo(p, &env, e),
                        None => Th::done(V::Opaque("missing binding".into())),
                    };
                    env = extend(&env, name, t);
                }
                match b.body.as_ref() {
                    Some(body) => self.eval(p, &env, body),
                    None => V::Opaque("let without body".into()),
                }
            }
            S::Nil(_) => V::Nil,
            S::Cons(c) => {
                let mut acc = th(&c.tail);
                for x in c.front.iter().rev() {
                    acc = Th::done(V::Cons(Th::todo(p, env, x), acc));
                }
                self.force(&acc)
            }
            S::OptionalNone(_) => V::None_,
            S::OptionalSome(x) => V::Some_(th(&x.value)),
            S::Update(u) => V::Upd(p, env.clone(), u),
            S::Throw(_) => V::Fail("exception thrown".into()),
            _ => V::Opaque(format!("{} expressions", expr_kind(sum))),
        }
    }

    fn field_th(&self, p: P<'a>, env: &Env<'a>, f: &'a lf::FieldWithExpr) -> Th<'a> {
        match f.expr.as_ref() {
            Some(e) => Th::todo(p, env, e),
            None => Th::done(V::Opaque("missing field".into())),
        }
    }

    /// Push an operation through `if`: `f(if c then a else b)` becomes
    /// `if c then f(a) else f(b)`.
    fn lift(&self, v: V<'a>, f: &dyn Fn(V<'a>) -> V<'a>) -> V<'a> {
        match v {
            V::Ite(c, a, b) => V::Ite(
                c,
                Th::done(self.lift(self.force(&a), f)),
                Th::done(self.lift(self.force(&b), f)),
            ),
            V::Fail(_) | V::Opaque(_) => v,
            v => f(v),
        }
    }

    fn proj(&self, r: V<'a>, field: &str) -> V<'a> {
        self.lift(r, &|r| match r {
            V::Rec(fs) => match fs.iter().find(|(n, _)| n == field) {
                Some((_, t)) => self.force(t),
                None => V::Opaque(format!("no field {field}")),
            },
            V::Q(s) => V::Q(format!("{s}.{field}")),
            _ => V::Opaque(format!("projection .{field} of a non-record")),
        })
    }

    fn set_field(&self, r: V<'a>, field: &str, val: Th<'a>) -> V<'a> {
        self.lift(r, &|r| match r {
            V::Rec(fs) => {
                let mut fs = (*fs).clone();
                for f in fs.iter_mut() {
                    if f.0 == field {
                        f.1 = val.clone();
                    }
                }
                V::Rec(Rc::new(fs))
            }
            V::Q(s) => self.lift(self.force(&val), &|v| match atom(&v) {
                Some(q) => V::Q(format!("{{ ...{s}, {field}: {q} }}")),
                None => V::Opaque("record update with a structured value".into()),
            }),
            _ => V::Opaque("record update of a non-record".into()),
        })
    }

    fn apply(&self, f: V<'a>, args: Vec<Th<'a>>) -> V<'a> {
        if args.is_empty() {
            return f;
        }
        match f {
            V::Clo(c) => {
                let n = c.params.len().min(args.len());
                let mut env = c.env.clone();
                for (name, a) in c.params.iter().zip(&args) {
                    env = extend(&env, name.clone(), a.clone());
                }
                if n < c.params.len() {
                    V::Clo(Rc::new(Clo {
                        p: c.p,
                        env,
                        params: c.params[n..].to_vec(),
                        body: c.body,
                    }))
                } else {
                    let r = self.eval(c.p, &env, c.body);
                    self.apply(r, args[n..].to_vec())
                }
            }
            V::Prim(b, have) => {
                let mut all = (*have).clone();
                all.extend(args);
                match arity(b) {
                    None => V::Opaque(format!("builtin {}", b.as_str_name())),
                    Some(k) if all.len() < k => V::Prim(b, Rc::new(all)),
                    Some(k) => {
                        let rest = all.split_off(k);
                        let r = self.builtin(b, &all);
                        self.apply(r, rest)
                    }
                }
            }
            V::Ite(c, a, b) => V::Ite(
                c,
                Th::done(self.apply(self.force(&a), args.clone())),
                Th::done(self.apply(self.force(&b), args)),
            ),
            V::Fail(_) | V::Opaque(_) => f,
            _ => V::Opaque("application of a non-function".into()),
        }
    }

    fn builtin(&self, b: BF, args: &[Th<'a>]) -> V<'a> {
        match b {
            BF::Error => return V::Fail("error".into()),
            BF::Trace => return self.force(&args[1]),
            _ => {}
        }
        let vs: Vec<V<'a>> = args.iter().map(|a| self.force(a)).collect();
        if let Some(v) = vs.iter().find(|v| matches!(v, V::Fail(_) | V::Opaque(_))) {
            return v.clone();
        }
        if let Some(i) = vs.iter().position(|v| matches!(v, V::Ite(..))) {
            let V::Ite(c, x, y) = &vs[i] else {
                unreachable!()
            };
            let with = |t: &Th<'a>| {
                let mut a = args.to_vec();
                a[i] = t.clone();
                Th::done(self.builtin(b, &a))
            };
            return V::Ite(c.clone(), with(x), with(y));
        }
        let bin = |op: &str| match (atom(&vs[0]), atom(&vs[1])) {
            (Some(x), Some(y)) => V::Q(format!("({x} {op} {y})")),
            _ => V::Opaque(format!("{} on structured values", b.as_str_name())),
        };
        use V::{Int, Text};
        match b {
            BF::AddInt64 | BF::AddNumeric => match (&vs[0], &vs[1]) {
                (Int(x), Int(y)) => Int(x + y),
                _ => bin("+"),
            },
            BF::SubInt64 | BF::SubNumeric => match (&vs[0], &vs[1]) {
                (Int(x), Int(y)) => Int(x - y),
                _ => bin("-"),
            },
            BF::MulInt64 => match (&vs[0], &vs[1]) {
                (Int(x), Int(y)) => Int(x * y),
                _ => bin("*"),
            },
            BF::Less | BF::LessEq | BF::Greater | BF::GreaterEq | BF::Equal => {
                let op = match b {
                    BF::Less => "<",
                    BF::LessEq => "<=",
                    BF::Greater => ">",
                    BF::GreaterEq => ">=",
                    _ => "==",
                };
                let ord = match (&vs[0], &vs[1]) {
                    (Int(x), Int(y)) => Some(x.cmp(y)),
                    (Text(x), Text(y)) => Some(x.cmp(y)),
                    (V::Bool(x), V::Bool(y)) => Some(x.cmp(y)),
                    _ => None,
                };
                match ord {
                    Some(o) => V::Bool(match op {
                        "<" => o.is_lt(),
                        "<=" => o.is_le(),
                        ">" => o.is_gt(),
                        ">=" => o.is_ge(),
                        _ => o.is_eq(),
                    }),
                    None => bin(op),
                }
            }
            BF::AppendText => match (&vs[0], &vs[1]) {
                (Text(x), Text(y)) => Text(format!("{x}{y}")),
                _ => V::Opaque("text concatenation of symbolic text".into()),
            },
            // Parties are modelled as their text: partyFromText always succeeds.
            BF::TextToParty => V::Some_(Th::done(vs[0].clone())),
            _ => V::Opaque(format!("builtin {}", b.as_str_name())),
        }
    }

    fn case(&self, p: P<'a>, env: &Env<'a>, s: V<'a>, alts: &'a [lf::CaseAlt]) -> V<'a> {
        use lf::case_alt::Sum as A;
        let body = |a: &'a lf::CaseAlt, env: &Env<'a>| match a.body.as_ref() {
            Some(b) => self.eval(p, env, b),
            None => V::Opaque("alternative without body".into()),
        };
        match s {
            V::Fail(_) | V::Opaque(_) => s,
            V::Ite(c, a, b) => V::Ite(
                c,
                Th::done(self.case(p, env, self.force(&a), alts)),
                Th::done(self.case(p, env, self.force(&b), alts)),
            ),
            V::Q(q) => {
                let find = |want: lf::BuiltinCon| {
                    alts.iter().find(|a| match a.sum.as_ref() {
                        Some(A::BuiltinCon(c)) => lf::BuiltinCon::try_from(*c) == Ok(want),
                        Some(A::Default(_)) => true,
                        _ => false,
                    })
                };
                match (
                    find(lf::BuiltinCon::ConTrue),
                    find(lf::BuiltinCon::ConFalse),
                ) {
                    (Some(t), Some(f)) => {
                        let mk = |a: &'a lf::CaseAlt| match a.body.as_ref() {
                            Some(b) => Th::todo(p, env, b),
                            None => Th::done(V::Opaque("alternative without body".into())),
                        };
                        V::Ite(q, mk(t), mk(f))
                    }
                    _ => V::Opaque("pattern match on a symbolic non-boolean value".into()),
                }
            }
            s => {
                for a in alts {
                    let hit: Option<Env<'a>> = match (a.sum.as_ref(), &s) {
                        (Some(A::Default(_)), _) => Some(env.clone()),
                        (Some(A::BuiltinCon(c)), v) => {
                            let ok = match (lf::BuiltinCon::try_from(*c), v) {
                                (Ok(lf::BuiltinCon::ConTrue), V::Bool(true)) => true,
                                (Ok(lf::BuiltinCon::ConFalse), V::Bool(false)) => true,
                                (Ok(lf::BuiltinCon::ConUnit), V::Unit) => true,
                                _ => false,
                            };
                            ok.then(|| env.clone())
                        }
                        (Some(A::Variant(x)), V::Variant(n, t)) => (p.id(x.variant_interned_str)
                            == *n)
                            .then(|| extend(env, p.id(x.binder_interned_str), t.clone())),
                        (Some(A::Enum(x)), V::Enum(n)) => {
                            (p.id(x.constructor_interned_str) == *n).then(|| env.clone())
                        }
                        (Some(A::Nil(_)), V::Nil) => Some(env.clone()),
                        (Some(A::Cons(x)), V::Cons(h, t)) => {
                            let e = extend(env, p.id(x.var_head_interned_str), h.clone());
                            Some(extend(&e, p.id(x.var_tail_interned_str), t.clone()))
                        }
                        (Some(A::OptionalNone(_)), V::None_) => Some(env.clone()),
                        (Some(A::OptionalSome(x)), V::Some_(t)) => {
                            Some(extend(env, p.id(x.var_body_interned_str), t.clone()))
                        }
                        _ => None,
                    };
                    if let Some(e) = hit {
                        return body(a, &e);
                    }
                }
                V::Fail("no matching case alternative".into())
            }
        }
    }
}

fn expr_kind(s: &lf::expr::Sum) -> &'static str {
    use lf::expr::Sum as S;
    match s {
        S::ToAny(_) | S::FromAny(_) | S::TypeRep(_) => "Any/TypeRep",
        S::ToAnyException(_) | S::FromAnyException(_) => "exception conversion",
        S::ToInterface(_)
        | S::FromInterface(_)
        | S::CallInterface(_)
        | S::SignatoryInterface(_)
        | S::ObserverInterface(_)
        | S::ViewInterface(_)
        | S::UnsafeFromInterface(_)
        | S::InterfaceTemplateTypeRep(_)
        | S::ToRequiredInterface(_)
        | S::FromRequiredInterface(_)
        | S::UnsafeFromRequiredInterface(_) => "interface",
        _ => "unsupported",
    }
}

// ------------------------------------------------------- ledger runner

#[derive(Clone, Copy, PartialEq)]
enum QTy {
    Str,
    Int,
    Bool,
    /// Contract id of a modelled template (index), if known.
    Cid(Option<usize>),
}

impl QTy {
    fn quint(self) -> &'static str {
        match self {
            QTy::Str => "str",
            QTy::Int | QTy::Cid(_) => "int",
            QTy::Bool => "bool",
        }
    }
}

struct Tmpl<'a> {
    key: Key,
    /// Quint name of the record type; the map is `<name>_acs`.
    name: String,
    p: P<'a>,
    def: &'a lf::DefTemplate,
    fields: Vec<(String, QTy)>,
}

#[derive(Clone)]
enum Step {
    Guard(String),
    Let(String, String),
}

#[derive(Clone)]
struct Tx {
    steps: Vec<Step>,
    /// Current value of each template's contract map.
    maps: BTreeMap<usize, String>,
    created: u32,
}

impl Tx {
    fn guard(&mut self, g: String) {
        if g != "true" {
            self.steps.push(Step::Guard(g));
        }
    }
}

/// `Ok(None)` means the path is infeasible (the transaction is rejected).
type R<T> = Result<Option<T>, String>;

struct Gen<'w, 'a> {
    ev: Ev<'w, 'a>,
    tmpls: Vec<Tmpl<'a>>,
    fresh: Cell<u32>,
}

impl<'w, 'a> Gen<'w, 'a> {
    fn fresh(&self, base: &str) -> String {
        let n = self.fresh.get() + 1;
        self.fresh.set(n);
        format!("{base}{n}")
    }

    fn map<'t>(&self, tx: &'t Tx, ti: usize) -> String {
        tx.maps
            .get(&ti)
            .cloned()
            .unwrap_or_else(|| format!("{}_acs", self.tmpls[ti].name))
    }

    fn tmpl_of(&self, p: P<'a>, t: Option<&lf::TypeConId>) -> Result<usize, String> {
        let k = p.tycon(t).absolute(&p.id);
        self.tmpls
            .iter()
            .position(|x| x.key == k)
            .ok_or_else(|| format!("template {}:{} is not modelled", k.1, k.2))
    }

    fn to_q(&self, tx: &mut Tx, v: V<'a>) -> R<String> {
        Ok(Some(match v {
            V::Fail(_) => return Ok(None),
            V::Opaque(r) => return Err(r),
            V::Ite(c, a, b) => {
                let (va, vb) = (self.ev.force(&a), self.ev.force(&b));
                match (matches!(va, V::Fail(_)), matches!(vb, V::Fail(_))) {
                    (true, true) => return Ok(None),
                    (false, true) => {
                        tx.guard(c);
                        return self.to_q(tx, va);
                    }
                    (true, false) => {
                        tx.guard(format!("not({c})"));
                        return self.to_q(tx, vb);
                    }
                    _ => {
                        let Some(x) = self.to_q(tx, va)? else {
                            return Ok(None);
                        };
                        let Some(y) = self.to_q(tx, vb)? else {
                            return Ok(None);
                        };
                        format!("(if ({c}) {x} else {y})")
                    }
                }
            }
            V::Rec(fs) => {
                let mut parts = Vec::new();
                for (n, t) in fs.iter() {
                    let Some(q) = self.to_q(tx, self.ev.force(t))? else {
                        return Ok(None);
                    };
                    parts.push(format!("{n}: {q}"));
                }
                format!("{{ {} }}", parts.join(", "))
            }
            v => match atom(&v) {
                Some(q) => q,
                None => return Err("value with no Quint representation".into()),
            },
        }))
    }

    fn to_guard(&self, tx: &mut Tx, v: V<'a>) -> R<()> {
        match v {
            V::Bool(true) => Ok(Some(())),
            V::Bool(false) | V::Fail(_) => Ok(None),
            V::Ite(c, a, b) => {
                let (va, vb) = (self.ev.force(&a), self.ev.force(&b));
                let fails = |v: &V| matches!(v, V::Fail(_) | V::Bool(false));
                if fails(&vb) {
                    tx.guard(c);
                    self.to_guard(tx, va)
                } else if fails(&va) {
                    tx.guard(format!("not({c})"));
                    self.to_guard(tx, vb)
                } else {
                    let Some(q) = self.to_q(tx, V::Ite(c, Th::done(va), Th::done(vb)))? else {
                        return Ok(None);
                    };
                    tx.guard(q);
                    Ok(Some(()))
                }
            }
            v => {
                let Some(q) = self.to_q(tx, v)? else {
                    return Ok(None);
                };
                tx.guard(q);
                Ok(Some(()))
            }
        }
    }

    /// A `List Party` value as a Quint `Set(...)`. Empty lists make the
    /// path infeasible (Daml rejects empty signatories and controllers).
    fn parties(&self, tx: &mut Tx, v: V<'a>) -> R<String> {
        let mut out = Vec::new();
        let mut cur = v;
        loop {
            match cur {
                V::Nil => break,
                V::Cons(h, t) => {
                    let Some(q) = self.to_q(tx, self.ev.force(&h))? else {
                        return Ok(None);
                    };
                    if !out.contains(&q) {
                        out.push(q);
                    }
                    cur = self.ev.force(&t);
                }
                V::Fail(_) => return Ok(None),
                V::Opaque(r) => return Err(r),
                _ => return Err("party list is not a concrete list".into()),
            }
        }
        if out.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!("Set({})", out.join(", "))))
    }

    fn tmpl_env(&self, ti: usize, this: &str) -> Env<'a> {
        let t = &self.tmpls[ti];
        extend(
            &None,
            t.p.id(t.def.param_interned_str),
            Th::done(V::Q(this.into())),
        )
    }

    fn eval_in(&self, ti: usize, env: &Env<'a>, e: Option<&'a lf::Expr>) -> V<'a> {
        match e {
            Some(e) => self.ev.eval(self.tmpls[ti].p, env, e),
            None => V::Nil,
        }
    }

    fn signatories(&self, tx: &mut Tx, ti: usize, this: &str) -> R<String> {
        let env = self.tmpl_env(ti, this);
        let v = self.eval_in(ti, &env, self.tmpls[ti].def.signatories.as_ref());
        self.parties(tx, v)
    }

    fn stakeholders(&self, tx: &mut Tx, ti: usize, this: &str) -> R<String> {
        let Some(s) = self.signatories(tx, ti, this)? else {
            return Ok(None);
        };
        let env = self.tmpl_env(ti, this);
        let o = self.eval_in(ti, &env, self.tmpls[ti].def.observers.as_ref());
        if matches!(o, V::Nil) {
            return Ok(Some(s));
        }
        let Some(o) = self.parties(tx, o)? else {
            return Ok(Some(s));
        };
        Ok(Some(format!("{s}.union({o})")))
    }

    fn create(
        &self,
        mut tx: Tx,
        ti: usize,
        payload: V<'a>,
        auth: &str,
    ) -> Result<Vec<(Tx, V<'a>)>, String> {
        let Some(q) = self.to_q(&mut tx, payload)? else {
            return Ok(vec![]);
        };
        let r = self.fresh("c");
        tx.steps.push(Step::Let(r.clone(), q));
        let env = self.tmpl_env(ti, &r);
        if let Some(pc) = self.tmpls[ti].def.precond.as_ref() {
            let v = self.eval_in(ti, &env, Some(pc));
            if self.to_guard(&mut tx, v)?.is_none() {
                return Ok(vec![]);
            }
        }
        let Some(sigs) = self.signatories(&mut tx, ti, &r)? else {
            return Ok(vec![]);
        };
        tx.guard(format!("{sigs}.subseteq({auth})"));
        let cid = format!("(nextCid + {})", tx.created);
        tx.created += 1;
        let m = self.fresh(&format!("{}_", self.tmpls[ti].name));
        let cur = self.map(&tx, ti);
        tx.steps
            .push(Step::Let(m.clone(), format!("{cur}.put({cid}, {r})")));
        tx.maps.insert(ti, m);
        Ok(vec![(tx, V::Q(cid))])
    }

    fn fetch(
        &self,
        mut tx: Tx,
        ti: usize,
        cid: V<'a>,
        auth: &str,
    ) -> Result<Vec<(Tx, V<'a>)>, String> {
        let Some(c) = self.to_q(&mut tx, cid)? else {
            return Ok(vec![]);
        };
        let cur = self.map(&tx, ti);
        tx.guard(format!("{cur}.keys().contains({c})"));
        let r = self.fresh("f");
        tx.steps
            .push(Step::Let(r.clone(), format!("{cur}.get({c})")));
        let Some(stk) = self.stakeholders(&mut tx, ti, &r)? else {
            return Ok(vec![]);
        };
        tx.guard(format!("{stk}.exists(p => {auth}.contains(p))"));
        Ok(vec![(tx, V::Q(r))])
    }

    fn exercise(
        &self,
        mut tx: Tx,
        ti: usize,
        cname: &str,
        cid: V<'a>,
        arg: Th<'a>,
        auth: &str,
    ) -> Result<Vec<(Tx, V<'a>)>, String> {
        let t = &self.tmpls[ti];
        let Some(ch) = t
            .def
            .choices
            .iter()
            .find(|c| t.p.id(c.name_interned_str) == cname)
        else {
            return Err(format!("choice {cname} not found"));
        };
        let Some(c) = self.to_q(&mut tx, cid)? else {
            return Ok(vec![]);
        };
        let cur = self.map(&tx, ti);
        tx.guard(format!("{cur}.keys().contains({c})"));
        let r = self.fresh("x");
        tx.steps
            .push(Step::Let(r.clone(), format!("{cur}.get({c})")));
        let mut env = self.tmpl_env(ti, &r);
        env = extend(
            &env,
            t.p.id(ch.self_binder_interned_str),
            Th::done(V::Q(c.clone())),
        );
        if let Some(a) = &ch.arg_binder {
            env = extend(&env, t.p.id(a.var_interned_str), arg);
        }
        let ctrl = self.eval_in(ti, &env, ch.controllers.as_ref());
        let Some(ctrl) = self.parties(&mut tx, ctrl)? else {
            return Ok(vec![]);
        };
        tx.guard(format!("{ctrl}.subseteq({auth})"));
        let Some(sigs) = self.signatories(&mut tx, ti, &r)? else {
            return Ok(vec![]);
        };
        if ch.consuming {
            let m = self.fresh(&format!("{}_", t.name));
            tx.steps.push(Step::Let(
                m.clone(),
                format!("{cur}.keys().exclude(Set({c})).mapBy(k => {cur}.get(k))"),
            ));
            tx.maps.insert(ti, m);
        }
        let auth2 = format!("{sigs}.union({ctrl})");
        let body = self.eval_in(ti, &env, ch.update.as_ref());
        self.run(tx, body, &auth2)
    }

    fn run(&self, mut tx: Tx, v: V<'a>, auth: &str) -> Result<Vec<(Tx, V<'a>)>, String> {
        use lf::update::Sum as U;
        match v {
            V::Fail(_) => Ok(vec![]),
            V::Opaque(r) => Err(r),
            V::Ite(c, a, b) => {
                let mut t2 = tx.clone();
                tx.guard(c.clone());
                t2.guard(format!("not({c})"));
                let mut out = self.run(tx, self.ev.force(&a), auth)?;
                out.extend(self.run(t2, self.ev.force(&b), auth)?);
                Ok(out)
            }
            V::Upd(p, env, u) => {
                let ev = |x: &'a Option<Box<lf::Expr>>| match x {
                    Some(x) => self.ev.eval(p, &env, x),
                    None => V::Opaque("missing expression".into()),
                };
                match u.sum.as_ref() {
                    Some(U::Pure(x)) => Ok(vec![(tx, ev(&x.expr))]),
                    Some(U::Block(b)) => {
                        self.block(tx, p, env.clone(), &b.bindings, b.body.as_deref(), auth)
                    }
                    Some(U::EmbedExpr(x)) => self.run(tx, ev(&x.body), auth),
                    Some(U::Create(c)) => {
                        let ti = self.tmpl_of(p, c.template.as_ref())?;
                        self.create(tx, ti, ev(&c.expr), auth)
                    }
                    Some(U::Fetch(f)) => {
                        let ti = self.tmpl_of(p, f.template.as_ref())?;
                        self.fetch(tx, ti, ev(&f.cid), auth)
                    }
                    Some(U::Exercise(x)) => {
                        let ti = self.tmpl_of(p, x.template.as_ref())?;
                        let arg = match x.arg.as_deref() {
                            Some(a) => Th::todo(p, &env, a),
                            None => Th::done(V::Unit),
                        };
                        self.exercise(tx, ti, &p.id(x.choice_interned_str), ev(&x.cid), arg, auth)
                    }
                    Some(other) => Err(format!("{} updates", update_kind(other))),
                    None => Err("empty update".into()),
                }
            }
            _ => Err("expected an update".into()),
        }
    }

    fn block(
        &self,
        tx: Tx,
        p: P<'a>,
        env: Env<'a>,
        binds: &'a [lf::Binding],
        body: Option<&'a lf::Expr>,
        auth: &str,
    ) -> Result<Vec<(Tx, V<'a>)>, String> {
        let Some((b, rest)) = binds.split_first() else {
            let v = match body {
                Some(e) => self.ev.eval(p, &env, e),
                None => V::Opaque("block without body".into()),
            };
            return self.run(tx, v, auth);
        };
        let v = match b.bound.as_ref() {
            Some(e) => self.ev.eval(p, &env, e),
            None => V::Opaque("missing binding".into()),
        };
        let name = b
            .binder
            .as_ref()
            .map(|x| p.id(x.var_interned_str))
            .unwrap_or_default();
        let mut out = Vec::new();
        for (t, r) in self.run(tx, v, auth)? {
            let env2 = extend(&env, name.clone(), Th::done(r));
            out.extend(self.block(t, p, env2, rest, body, auth)?);
        }
        Ok(out)
    }
}

fn update_kind(u: &lf::update::Sum) -> &'static str {
    use lf::update::Sum as U;
    match u {
        U::GetTime(_) | U::LedgerTimeLt(_) => "ledger time",
        U::ExerciseByKey(_) | U::FetchByKey(_) | U::QueryNByKey(_) => "contract key",
        U::TryCatch(_) => "try/catch",
        U::CreateInterface(_)
        | U::ExerciseInterface(_)
        | U::FetchInterface(_)
        | U::UnpackInterface(_) => "interface",
        _ => "unsupported",
    }
}

// ------------------------------------------------------------ output

pub struct Options {
    pub parties: Vec<String>,
    pub amounts: Vec<i64>,
    pub source: String,
}

pub struct Output {
    pub module_name: String,
    pub text: String,
    pub actions: Vec<String>,
    pub skipped: Vec<(String, String)>,
    /// Translated actions with their number of paths, for coverage reports.
    pub translated: Vec<(String, usize)>,
}

fn ident(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn render(steps: &[Step], assigns: &[String], ind: usize) -> String {
    let pad = " ".repeat(ind);
    let pad2 = " ".repeat(ind + 2);
    match steps.first() {
        None => format!(
            "all {{\n{}\n{pad}}}",
            assigns
                .iter()
                .map(|a| format!("{pad2}{a},"))
                .collect::<Vec<_>>()
                .join("\n")
        ),
        Some(Step::Guard(_)) => {
            let n = steps
                .iter()
                .take_while(|s| matches!(s, Step::Guard(_)))
                .count();
            let mut s = String::from("all {\n");
            for st in &steps[..n] {
                if let Step::Guard(g) = st {
                    let _ = writeln!(s, "{pad2}{g},");
                }
            }
            let _ = write!(
                s,
                "{pad2}{},\n{pad}}}",
                render(&steps[n..], assigns, ind + 2)
            );
            s
        }
        Some(Step::Let(..)) => {
            let n = steps
                .iter()
                .take_while(|s| matches!(s, Step::Let(..)))
                .count();
            let mut s = String::from("{\n");
            for st in &steps[..n] {
                if let Step::Let(v, e) = st {
                    let _ = writeln!(s, "{pad2}val {v} = {e}");
                }
            }
            let _ = write!(
                s,
                "{pad2}{}\n{pad}}}",
                render(&steps[n..], assigns, ind + 2)
            );
            s
        }
    }
}

fn field_ty(w: &World, p: &LoadedPackage, t: &lf::Type, tmpls: &[Key]) -> Option<QTy> {
    use lf::r#type::Sum as T;
    // `Numeric 10` is `TApp(Builtin NUMERIC, 10)`; `ContractId T` may be either form.
    if let Some(T::Tapp(a)) = p.ty(t).sum.as_ref() {
        let head = field_ty(w, p, a.lhs.as_ref()?, tmpls)?;
        if head == QTy::Cid(None) {
            if let Some(T::Con(c)) = a.rhs.as_ref().map(|r| p.ty(r)).and_then(|r| r.sum.as_ref()) {
                let k = p.tycon(c.tycon.as_ref()).absolute(&p.id);
                return Some(QTy::Cid(tmpls.iter().position(|x| *x == k)));
            }
        }
        return Some(head);
    }
    match p.ty(t).sum.as_ref()? {
        T::Builtin(b) => Some(match lf::BuiltinType::try_from(b.builtin).ok()? {
            lf::BuiltinType::Party | lf::BuiltinType::Text => QTy::Str,
            lf::BuiltinType::Int64 | lf::BuiltinType::Numeric => QTy::Int,
            lf::BuiltinType::Bool => QTy::Bool,
            lf::BuiltinType::ContractId => {
                let target = b.args.first().and_then(|a| match p.ty(a).sum.as_ref() {
                    Some(T::Con(c)) => {
                        let k = p.tycon(c.tycon.as_ref()).absolute(&p.id);
                        tmpls.iter().position(|x| *x == k)
                    }
                    _ => None,
                });
                QTy::Cid(target)
            }
            _ => return None,
        }),
        T::Con(_) => {
            // newtypes and synonyms are not unfolded
            let _ = w;
            None
        }
        _ => None,
    }
}

/// Record fields of the data type behind `ty`, with their Quint types.
/// A short name for the kind of an unsupported type, for coverage reports.
fn describe_ty(w: &World, p: &LoadedPackage, t: &lf::Type) -> String {
    use lf::r#type::Sum as T;
    match p.ty(t).sum.as_ref() {
        Some(T::Tapp(a)) => match a.lhs.as_ref() {
            Some(l) => describe_ty(w, p, l),
            None => "type application".into(),
        },
        Some(T::Builtin(b)) => lf::BuiltinType::try_from(b.builtin)
            .map(|x| x.as_str_name().to_string())
            .unwrap_or_else(|_| "builtin".into()),
        Some(T::Con(_)) => match w.data_type(p, t) {
            Some((_, dt)) => match dt.data_cons.as_ref() {
                Some(lf::def_data_type::DataCons::Record(_)) => "record".into(),
                Some(lf::def_data_type::DataCons::Variant(_)) => "variant".into(),
                Some(lf::def_data_type::DataCons::Enum(_)) => "enum".into(),
                Some(lf::def_data_type::DataCons::Interface(_)) => "interface".into(),
                None => "data type".into(),
            },
            None => "unknown data type".into(),
        },
        Some(T::Var(_)) => "type variable".into(),
        Some(T::Struct(_)) => "struct".into(),
        Some(T::Forall(_)) => "forall".into(),
        _ => "other".into(),
    }
}

fn record_fields(
    w: &World,
    p: &LoadedPackage,
    ty: &lf::Type,
    tmpls: &[Key],
) -> Result<Vec<(String, QTy)>, String> {
    let (owner, dt) = w.data_type(p, ty).ok_or("type is not a data type")?;
    let Some(lf::def_data_type::DataCons::Record(r)) = dt.data_cons.as_ref() else {
        return Err("not a record type".into());
    };
    r.fields
        .iter()
        .map(|f| {
            let n = owner.id(f.field_interned_str);
            let t = f.r#type.as_ref().ok_or("field without type")?;
            field_ty(w, owner, t, tmpls)
                .map(|q| (n.clone(), q))
                .ok_or_else(|| {
                    format!(
                        "field `{n}` has a type the model does not support ({})",
                        describe_ty(w, owner, t)
                    )
                })
        })
        .collect()
}

pub fn generate(w: &World, main: &LoadedPackage, opts: &Options) -> Result<Output, String> {
    let module_name = ident(&main.name());
    let mut skipped = Vec::new();

    // Templates of the main package with flat, supported payloads.
    let mut cands: Vec<(Key, String, &lf::DefTemplate, String)> = Vec::new();
    for m in &main.pkg.modules {
        let module = main.dname(m.name_interned_dname);
        for tp in &m.templates {
            let n = main.dname(tp.tycon_interned_dname);
            cands.push((
                (main.id.clone(), module.clone(), n.clone()),
                ident(&n),
                tp,
                module.clone(),
            ));
        }
    }
    let keys: Vec<Key> = cands.iter().map(|c| c.0.clone()).collect();
    let mut tmpls = Vec::new();
    for (key, name, def, module) in &cands {
        let ty = lf::Type {
            sum: Some(lf::r#type::Sum::Con(lf::r#type::Con {
                tycon: Some(lf::TypeConId {
                    module: Some(lf::ModuleId {
                        package_id: Some(lf::SelfOrImportedPackageId {
                            sum: Some(lf::self_or_imported_package_id::Sum::SelfPackageId(
                                lf::Unit {},
                            )),
                        }),
                        module_name_interned_dname: main
                            .pkg
                            .modules
                            .iter()
                            .find(|m| main.dname(m.name_interned_dname) == *module)
                            .map(|m| m.name_interned_dname)
                            .unwrap_or_default(),
                    }),
                    name_interned_dname: def.tycon_interned_dname,
                }),
                args: vec![],
            })),
        };
        match record_fields(w, main, &ty, &keys) {
            Ok(fields) => tmpls.push(Tmpl {
                key: key.clone(),
                name: name.clone(),
                p: main,
                def,
                fields,
            }),
            Err(e) => {
                skipped.push((
                    format!("create {}", ident(&key.2)),
                    format!("template not modelled: {e}"),
                ));
                for c in &def.choices {
                    skipped.push((
                        format!("{}.{}", ident(&key.2), main.id(c.name_interned_str)),
                        format!("template not modelled: {e}"),
                    ));
                }
            }
        }
    }
    // Fix contract-id targets now that the modelled set is known.
    let modelled: Vec<Key> = tmpls.iter().map(|t| t.key.clone()).collect();
    for t in tmpls.iter_mut() {
        for f in t.fields.iter_mut() {
            if let QTy::Cid(Some(i)) = f.1 {
                f.1 = QTy::Cid(modelled.iter().position(|k| *k == keys[i]));
            }
        }
    }

    let g = Gen {
        ev: Ev {
            w,
            fuel: Cell::new(0),
            globals: RefCell::new(HashMap::new()),
        },
        tmpls,
        fresh: Cell::new(0),
    };

    let domain = |q: QTy| -> Option<String> {
        Some(match q {
            QTy::Str => "PARTIES".into(),
            QTy::Int => "AMOUNTS".into(),
            QTy::Bool => "Set(true, false)".into(),
            QTy::Cid(Some(i)) => format!("{}_acs.keys()", g.tmpls[i].name),
            QTy::Cid(None) => return None,
        })
    };

    let assigns = |tx: &Tx, label: &str| -> Vec<String> {
        let mut a = Vec::new();
        for (i, t) in g.tmpls.iter().enumerate() {
            a.push(format!("{}_acs' = {}", t.name, g.map(tx, i)));
        }
        for t in &g.tmpls {
            a.push(format!("prev_{0}_acs' = {0}_acs", t.name));
        }
        a.push(format!("nextCid' = nextCid + {}", tx.created));
        a.push("lastActor' = actor".into());
        a.push(format!("lastAction' = {}", quote(label)));
        a
    };

    let emit =
        |label: &str, nondets: &[(String, String)], pre: Vec<Step>, paths: Vec<Tx>| -> String {
            let mut s = String::new();
            for (n, d) in nondets {
                let _ = writeln!(s, "    nondet {n} = {d}.oneOf()");
            }
            let empty = Tx {
                steps: pre,
                maps: BTreeMap::new(),
                created: 0,
            };
            let body = if paths.is_empty() {
                render(&[Step::Guard("false".into())], &assigns(&empty, label), 4)
            } else if paths.len() == 1 {
                render(&paths[0].steps, &assigns(&paths[0], label), 4)
            } else {
                let mut b = String::from("any {\n");
                for t in &paths {
                    let _ = writeln!(b, "      {},", render(&t.steps, &assigns(t, label), 6));
                }
                b.push_str("    }");
                b
            };
            let _ = writeln!(s, "    {body}");
            s
        };

    let mut translated: Vec<(String, usize)> = Vec::new();
    let mut actions = Vec::new();
    let mut bodies = String::new();

    // Top-level creates: any party may submit; signatories must be `actor`.
    for ti in 0..g.tmpls.len() {
        let t = &g.tmpls[ti];
        let label = format!("create {}", t.name);
        let mut nondets = vec![("actor".to_string(), "PARTIES".to_string())];
        let mut fields = Vec::new();
        let mut ok = true;
        for (f, q) in &t.fields {
            match domain(*q) {
                Some(d) => {
                    nondets.push((format!("v_{f}"), d));
                    fields.push((f.clone(), Th::done(V::Q(format!("v_{f}")))));
                }
                None => ok = false,
            }
        }
        if !ok {
            skipped.push((
                label,
                "a contract id field of an unmodelled template".into(),
            ));
            continue;
        }
        g.ev.fuel.set(200_000);
        let tx = Tx {
            steps: vec![],
            maps: BTreeMap::new(),
            created: 0,
        };
        match g.create(tx, ti, V::Rec(Rc::new(fields)), "Set(actor)") {
            Ok(paths) => {
                let npaths = paths.len();
                let an = format!("create_{}", t.name);
                let _ = writeln!(bodies, "  // {label}\n  action {an} = {{");
                bodies.push_str(&emit(
                    &label,
                    &nondets,
                    vec![],
                    paths.into_iter().map(|p| p.0).collect(),
                ));
                bodies.push_str("  }\n\n");
                actions.push(an);
                translated.push((label, npaths));
            }
            Err(e) => skipped.push((label, e)),
        }
    }

    // Choices.
    for ti in 0..g.tmpls.len() {
        let t = &g.tmpls[ti];
        for ch in &t.def.choices {
            let cname = t.p.id(ch.name_interned_str);
            let label = format!("{}.{}", t.name, cname);
            let arg_fields = match ch.arg_binder.as_ref().and_then(|b| b.r#type.as_ref()) {
                Some(ty) => match record_fields(w, t.p, ty, &modelled) {
                    Ok(f) => f,
                    Err(e) => {
                        skipped.push((label, format!("choice argument: {e}")));
                        continue;
                    }
                },
                None => vec![],
            };
            let mut nondets = vec![
                ("self".to_string(), format!("{}_acs.keys()", t.name)),
                ("actor".to_string(), "PARTIES".to_string()),
            ];
            let mut fields = Vec::new();
            let mut ok = true;
            for (f, q) in &arg_fields {
                match domain(*q) {
                    Some(d) => {
                        nondets.push((format!("a_{f}"), d));
                        fields.push((f.clone(), Th::done(V::Q(format!("a_{f}")))));
                    }
                    None => ok = false,
                }
            }
            if !ok {
                skipped.push((
                    label,
                    "argument holds a contract id of an unmodelled template".into(),
                ));
                continue;
            }
            g.ev.fuel.set(200_000);
            // The submitter must see the contract (be a stakeholder), unless
            // DISCLOSED is set (explicit disclosure / divulgence).
            let mut tx = Tx {
                steps: vec![],
                maps: BTreeMap::new(),
                created: 0,
            };
            let this0 = format!("{}_acs.get(self)", t.name);
            let res = (|| -> Result<Vec<Tx>, String> {
                let Some(stk) = g.stakeholders(&mut tx, ti, &this0)? else {
                    return Ok(vec![]);
                };
                tx.guard(format!("(DISCLOSED or {stk}.contains(actor))"));
                let paths = g.exercise(
                    tx.clone(),
                    ti,
                    &cname,
                    V::Q("self".into()),
                    Th::done(V::Rec(Rc::new(fields.clone()))),
                    "Set(actor)",
                )?;
                Ok(paths.into_iter().map(|p| p.0).collect())
            })();
            match res {
                Ok(paths) => {
                    let an = ident(&format!("{}_{}", t.name, cname));
                    let kind = if ch.consuming {
                        "consuming"
                    } else {
                        "NON-consuming"
                    };
                    let _ = writeln!(
                        bodies,
                        "  // choice {label} ({kind}, {} path(s))\n  action {an} = {{",
                        paths.len()
                    );
                    let npaths = paths.len();
                    bodies.push_str(&emit(&label, &nondets, vec![], paths));
                    bodies.push_str("  }\n\n");
                    actions.push(an);
                    translated.push((label, npaths));
                }
                Err(e) => skipped.push((label, e)),
            }
        }
    }
    for m in &main.pkg.modules {
        for i in &m.interfaces {
            for c in &i.choices {
                skipped.push((
                    format!(
                        "{}.{}",
                        main.dname(i.tycon_interned_dname),
                        main.id(c.name_interned_str)
                    ),
                    "interface choices are not translated yet".into(),
                ));
            }
        }
    }

    // Assemble.
    let mut s = String::new();
    let _ = writeln!(
        s,
        "// Generated by `lfaudit quint` from {} ({} {}, package id {}).\n\
         // Regenerate instead of editing; put properties in a module that imports this one.\n\
         //\n\
         // Model:\n\
         // - The ledger is one map per template, contract id -> payload. Contract ids are ints.\n\
         // - Each step is one transaction submitted by one party, `actor`: a top-level create,\n\
         //   or one choice exercised on one active contract with nondeterministic arguments.\n\
         // - Authorization follows Daml: creates need every signatory in the authorizers;\n\
         //   exercises need every controller; inside a choice the authorizers are the\n\
         //   contract's signatories plus the controllers. Fetches need a stakeholder among them.\n\
         // - The submitter must be a stakeholder of the exercised contract unless DISCLOSED.\n\
         // - Contract ids passed in choice arguments range over all active contracts.\n\
         // - `ensure`, `assert` and every other exception reject the transaction.\n\
         // - Parties and Text are str; Numeric and Int are int (no fractions).",
        opts.source,
        main.name(),
        main.version(),
        main.id
    );
    if !skipped.is_empty() {
        s.push_str("//\n// Not translated:\n");
        for (what, why) in &skipped {
            let _ = writeln!(s, "// - {what}: {why}");
        }
    }
    let _ = writeln!(s, "module {module_name} {{");
    let _ = writeln!(
        s,
        "  pure val PARTIES: Set[str] = Set({})",
        opts.parties
            .iter()
            .map(|p| quote(p))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(
        s,
        "  pure val AMOUNTS: Set[int] = Set({})",
        opts.amounts
            .iter()
            .map(|a| a.to_string())
            .collect::<Vec<_>>()
            .join(", ")
    );
    let _ = writeln!(s, "  pure val DISCLOSED: bool = false\n");
    for t in &g.tmpls {
        let fs: Vec<String> = t
            .fields
            .iter()
            .map(|(n, q)| format!("{n}: {}", q.quint()))
            .collect();
        let _ = writeln!(s, "  // template {}:{}", t.key.1, t.key.2);
        let _ = writeln!(s, "  type {} = {{ {} }}", t.name, fs.join(", "));
    }
    s.push('\n');
    for t in &g.tmpls {
        let _ = writeln!(s, "  var {0}_acs: int -> {0}", t.name);
        let _ = writeln!(s, "  var prev_{0}_acs: int -> {0}", t.name);
    }
    s.push_str("  var nextCid: int\n  var lastActor: str\n  var lastAction: str\n\n");
    s.push_str("  action init = all {\n");
    for t in &g.tmpls {
        let _ = writeln!(
            s,
            "    {0}_acs' = Map(),\n    prev_{0}_acs' = Map(),",
            t.name
        );
    }
    s.push_str("    nextCid' = 0,\n    lastActor' = \"\",\n    lastAction' = \"init\",\n  }\n\n");
    s.push_str(&bodies);
    let _ = writeln!(
        s,
        "  action step = any {{\n{}\n  }}\n}}",
        actions
            .iter()
            .map(|a| format!("    {a},"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    Ok(Output {
        module_name,
        text: s,
        actions,
        skipped,
        translated,
    })
}
