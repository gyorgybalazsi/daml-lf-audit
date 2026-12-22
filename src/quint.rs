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
//! Anything the evaluator cannot follow (contract keys, exceptions that are
//! caught, text building, recursive types, ...) makes that action "not
//! translated"; it is listed as a comment in the generated module.
//!
//! A translated action can still be narrower or wider than the Daml code,
//! and the module header says where:
//! - walks over symbolic lists are unrolled up to `MAX_LIST` elements, and
//!   with `--any-value` loops over lists of unknown length run up to
//!   `MAX_VALUES` times (the defaults); `--max-list` sets both ("Bounded");
//! - Numeric values are fixed-point ints with `NUM_SCALE` decimals and
//!   Daml's half-even rounding; a type or literal with more decimals is not
//!   translated;
//! - Int64 and Numeric overflow are not modelled (Quint ints are
//!   unbounded), nor is ROUND_NUMERIC's check of the requested scale;
//! - one submitter per transaction, unless `--multi-party` adds a second;
//! - evaluation is lazy, so a `let` whose value throws but is never used
//!   does not reject the transaction (the model allows a little more than
//!   the ledger, which can only add false alarms).

use crate::archive::LoadedPackage;
use crate::audit::World;
use crate::proto::daml_lf_2::{self as lf, BuiltinFunction as BF};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;

type P<'a> = &'a LoadedPackage;

/// Limits that keep the translation of one action small.
const MAX_EXPR: usize = 20_000;
/// The longest argument of a `pure def` call (issue #104): a longer one is
/// passed by inlining the call, as before.
const MAX_DEF_ARG: usize = 4_000;
/// The evaluation steps a `pure def`'s body may take (issue #104), out
/// of the action's `FUEL`.
const DEF_FUEL: u64 = 20_000;
/// The shortest body (in characters) written as a `pure def`.
const MIN_DEF_BODY: usize = 200;
const MAX_PATHS: usize = 64;
/// Evaluation steps per action.
const FUEL: u64 = 200_000;
/// Numeric values are fixed-point ints with this many decimals (Daml's
/// `Decimal` is `Numeric 10`): the int `n` stands for `n / 10^NUM_SCALE`.
/// Types with a larger scale are not translated.
const NUM_SCALE: u32 = 10;

fn pow10(k: u32) -> i128 {
    10i128.pow(k)
}

/// `n / d` rounded half to even, as Daml rounds Numeric results.
fn div_half_even(n: i128, d: i128) -> i128 {
    let (an, ad) = (n.abs(), d.abs());
    let (q, r) = (an / ad, an % ad);
    let q = if 2 * r > ad || (2 * r == ad && q % 2 == 1) {
        q + 1
    } else {
        q
    };
    if (n < 0) != (d < 0) {
        -q
    } else {
        q
    }
}

/// `MUL_NUMERIC` on fixed-point ints, with result scale `sc`: the exact
/// product has `2 * NUM_SCALE` decimals; round it half to even to `sc`
/// decimals, then scale back up. `None` if the i128 product overflows.
fn num_mul(x: i128, y: i128, sc: u32) -> Option<i128> {
    let xy = x.checked_mul(y)?;
    Some(div_half_even(xy, pow10(2 * NUM_SCALE - sc)) * pow10(NUM_SCALE - sc))
}

/// `DIV_NUMERIC` (`y != 0`): `x / y` with `sc` decimals is `x * 10^sc / y`,
/// rounded half to even. `None` if the i128 product overflows.
fn num_div(x: i128, y: i128, sc: u32) -> Option<i128> {
    let xm = x.checked_mul(pow10(sc))?;
    Some(div_half_even(xm, y) * pow10(NUM_SCALE - sc))
}

/// `CAST_NUMERIC` to scale `sc`: `None` when it would lose precision.
fn num_cast(x: i128, sc: u32) -> Option<i128> {
    (sc >= NUM_SCALE || x % pow10(NUM_SCALE - sc) == 0).then_some(x)
}

/// `ROUND_NUMERIC n x`: `x` rounded half to even to `n` decimals
/// (`n >= NUM_SCALE - 37`).
fn num_round(x: i128, n: i128) -> i128 {
    if n >= NUM_SCALE as i128 {
        x
    } else {
        let d = pow10((NUM_SCALE as i128 - n) as u32);
        div_half_even(x, d) * d
    }
}

/// A Daml-LF numeric literal (`"-1.50"`) as a fixed-point int and its scale.
fn parse_numeric(s: &str) -> Option<(i128, u32)> {
    let (neg, digits) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
    let scale = frac.len() as u32;
    if scale > NUM_SCALE || !frac.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let m = int
        .parse::<i128>()
        .ok()?
        .checked_mul(pow10(NUM_SCALE))?
        .checked_add(if frac.is_empty() {
            0
        } else {
            frac.parse::<i128>().ok()? * pow10(NUM_SCALE - scale)
        })?;
    Some((if neg { -m } else { m }, scale))
}

/// Symbolic lists are unrolled this many elements deep, unless `--max-list`
/// says otherwise.
const MAX_LIST: usize = 4;

/// Nondeterministic lists (choice arguments, `--any-value` values and the
/// lists of a domain) and loops over unknown lists take at most this many
/// elements, unless `--max-list` says otherwise.
const MAX_VALUES: usize = 2;

/// The largest `--max-list`.
pub const MAX_LIST_FLAG: usize = 16;

/// The list bounds of one translation (issue #54): `--max-list N` sets all
/// three to N.
#[derive(Clone, Copy)]
pub struct ListBounds {
    /// Loops over a symbolic list are unrolled this many elements deep.
    pub symbolic: usize,
    /// Nondeterministic lists and list domains hold at most this many.
    pub values: usize,
    /// Loops over an unknown list run at most this many times.
    pub unknown_loops: usize,
}

impl ListBounds {
    pub fn new(max_list: Option<usize>) -> Self {
        match max_list {
            Some(n) => ListBounds { symbolic: n, values: n, unknown_loops: n },
            None => ListBounds { symbolic: MAX_LIST, values: MAX_VALUES, unknown_loops: MAX_VALUES },
        }
    }
}

/// `Set(0, 1, ..., n)`.
fn upto(n: usize) -> String {
    format!("Set({})", (0..=n).map(|i| i.to_string()).collect::<Vec<_>>().join(", "))
}

/// --any-value: a `case` on an unknown value evaluates every alternative,
/// with what the pattern binds unknown too. A recursive function over an
/// unknown list (`DA.List.stripPrefix` under `DA.Text.splitOn`, `!!`, a
/// hand-written fold; the FOLDL/FOLDR builtins never get here) recurses on
/// the unknown tail without end, until the evaluation budget or the stack
/// runs out. Past this many nested `case`s on unknown values the evaluator
/// stops and returns an unknown value: as a plain value that is what the
/// `case` returns anyway, and an update it would have produced drops the
/// choice, with `ANY_TOO_DEEP` or with the reason of an enclosing `case` that
/// returns the unknown value on. A legitimate nesting deeper than this, which
/// decides updates, is dropped too.
const MAX_ANY_DEPTH: usize = 32;
const ANY_TOO_DEEP: &str = "case on an unknown value nested more than 32 deep";
type Key = (String, String, String);

// ---------------------------------------------------------------- values

#[derive(Clone)]
enum V<'a> {
    /// A symbolic value, as a Quint expression.
    Q(String),
    Int(i128),
    /// A Numeric literal: the fixed-point int (see `NUM_SCALE`) and the
    /// literal's own scale, which the scale-witness argument of
    /// MUL/DIV/CAST_NUMERIC carries.
    Num(i128, u32),
    Text(String),
    Bool(bool),
    Unit,
    Rec(Rc<Vec<(String, Th<'a>)>>),
    /// A variant value: the data type (if known), constructor, argument.
    Variant(Option<Key>, String, Th<'a>),
    Enum(Option<Key>, String),
    Nil,
    Cons(Th<'a>, Th<'a>),
    None_,
    Some_(Th<'a>),
    Clo(Rc<Clo<'a>>),
    Prim(BF, Rc<Vec<Th<'a>>>),
    /// `<`, `<=`, `>`, `>=` at a type Quint cannot order (text, parties,
    /// records, ...), and whether that type is Party or Text: computed on
    /// concrete values; parties and text ranked by `STR_RANK` (inside a sort
    /// comparator since #70, anywhere by default since #71); untranslatable
    /// otherwise.
    OrdPrim(BF, Rc<Vec<Th<'a>>>, bool),
    /// A DA.List sort or dedup function (the value, its arity, the
    /// arguments so far, its name). A fully concrete list (at most 100
    /// elements, the list literal limit) runs the Daml definition; any other
    /// list becomes a call of a Quint helper that ports Daml's algorithm
    /// (`Ev::sort_q`), because unrolling a merge sort over a symbolic list
    /// exhausts the budget even at five elements. A sort of a list of known
    /// length keeps its length. While `Ev::no_sort` is set, sorting works as
    /// before issue #70.
    Sorting(Rc<V<'a>>, usize, Rc<Vec<Th<'a>>>, Rc<str>),
    /// A daml-stdlib function the evaluator summarises as one Quint
    /// expression (`native_name`, issue #34): the Daml value, its arity, the
    /// arguments so far, its name. Applied to arguments `Ev::native` cannot
    /// summarise, it runs the Daml definition.
    Native(Rc<V<'a>>, usize, Rc<Vec<Th<'a>>>, &'static str),
    /// An update (not yet run) and the environment it closes over.
    Upd(P<'a>, Env<'a>, &'a lf::Update),
    /// `if cond then a else b` on a symbolic condition.
    Ite(String, Th<'a>, Th<'a>),
    /// A contract payload viewed through an interface: the template and
    /// the payload.
    Iface(Key, Th<'a>),
    /// Evaluation raised an exception: the transaction is rejected.
    #[allow(dead_code)]
    Fail(String),
    /// The evaluator does not model this.
    Opaque(String),
    /// A type argument, bound to a type variable in the environment of a
    /// `TyClo` (issue #74), or the key type `GENMAP_KEYS` and
    /// `GENMAP_VALUES` take as a first argument: the model type, or why
    /// there is none.
    Ty(Rc<Result<QTy, String>>),
    /// A type abstraction whose body needs its type arguments (see
    /// `Ev::needs_types`): its type parameters are bound at `TyApp`. Every
    /// other type abstraction is evaluated at once, its types ignored.
    TyClo(Rc<TyClo<'a>>),
    /// An update loop over a symbolic list (issue #57): `Gen::run` writes it
    /// as one Quint `foldl` where it can (`Gen::fold_loop`), and runs
    /// `unrolled`, today's unrolling, otherwise. Anywhere else it is that
    /// unrolling.
    Loop(Rc<LoopV<'a>>),
    /// The rest of a loop, in place of the step's accumulator while
    /// `Gen::fold_loop` runs one element's step: the name of the lambda's
    /// accumulator.
    LoopRest(String),
}

struct LoopV<'a> {
    left: bool,
    f: V<'a>,
    z: Th<'a>,
    /// The symbolic list, as a Quint expression.
    list: String,
    unrolled: Th<'a>,
    /// Whether unrolling marked the action as bounded.
    bounded: bool,
}

struct TyClo<'a> {
    p: P<'a>,
    env: Env<'a>,
    params: Vec<String>,
    body: &'a lf::Expr,
}

/// The environment name of a type variable: `'` cannot start a Daml-LF
/// identifier, so it never meets a term variable.
fn tyname(v: &str) -> String {
    format!("'{v}")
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

/// Quint keywords cannot be record field names.
const KEYWORDS: &[&str] = &[
    "module",
    "import",
    "export",
    "from",
    "as",
    "const",
    "var",
    "def",
    "val",
    "pure",
    "nondet",
    "action",
    "temporal",
    "assume",
    "type",
    "if",
    "else",
    "match",
    "all",
    "any",
    "and",
    "or",
    "iff",
    "implies",
    "not",
    "true",
    "false",
    "run",
    "invariant",
    "observation",
    "Set",
    "List",
    "Bool",
    "Int",
    "Nat",
    "str",
    "int",
    "bool",
];

/// A Daml field name as a Quint record field name.
fn fname(s: &str) -> String {
    let s = ident(s);
    // `x._1` is tuple projection in Quint, so Daml's tuple fields `_1`, `_2`
    // cannot be record field names there.
    let tuple_like =
        s.len() > 1 && s.starts_with('_') && s[1..].chars().all(|c| c.is_ascii_digit());
    if KEYWORDS.contains(&s.as_str()) || tuple_like {
        format!("{s}_")
    } else {
        s
    }
}

/// The Quint helpers for DA.List's sort and dedup functions (issue #70),
/// given the Quint constructors of Daml's `Ordering` (LT, EQ, GT). Each
/// ports the algorithm in `DA/List.daml` (digital-asset/daml,
/// sdk/compiler/damlc/daml-stdlib-src/DA/List.daml, read 2026-12-17), not
/// only its result, so that the output is Daml's for any comparator, also
/// one that is not a total preorder:
/// - `daMergeBy` is `mergeBy`: take from the right only on GT;
/// - `daSortBy` is `sortBy`: singleton lists, then `combinePairs` rounds
///   until one list is left (`foldBalanced1`); |xs| rounds always suffice;
/// - `daGroupHeads` is `map head . groupBy eq`, where `groupBy` compares each
///   element with the head of its group.
///
/// `Ev::sort_q` builds `dedupSortBy`, `dedupBy` and `uniqueBy` from these.
/// They are `def`s, not `pure def`s: their arguments read the state.
/// The helpers take Daml's `GT` (`EQ`) as an argument, because a model
/// with two daml-prim packages has two `Ordering` types.
fn sort_helpers() -> String {
    String::from(
        "  // DA.List's sort and dedup algorithms, for lists of unknown length.\n  \
         def daMergeBy(cmp, ordGt, xs, ys) =\n    \
         range(0, xs.length() + ys.length()).foldl({ out: [], i: 0, j: 0 }, (s, k) =>\n      \
         if (s.i >= xs.length()) { out: s.out.append(ys[s.j]), i: s.i, j: s.j + 1 }\n      \
         else if (s.j >= ys.length()) { out: s.out.append(xs[s.i]), i: s.i + 1, j: s.j }\n      \
         else if (cmp(xs[s.i], ys[s.j]) == ordGt) { out: s.out.append(ys[s.j]), i: s.i, j: s.j + 1 }\n      \
         else { out: s.out.append(xs[s.i]), i: s.i + 1, j: s.j }).out\n  \
         def daSortBy(xs, cmp, ordGt) =\n    \
         if (xs.length() == 0) xs\n    \
         else range(0, xs.length()).foldl(xs.foldl([], (acc, x) => acc.append([x])), (xss, r) =>\n      \
         if (xss.length() <= 1) xss\n      \
         else range(0, (xss.length() + 1) / 2).foldl([], (acc, k) =>\n        \
         if (2 * k + 1 < xss.length()) acc.append(daMergeBy(cmp, ordGt, xss[2 * k], xss[2 * k + 1]))\n        \
         else acc.append(xss[2 * k])))[0]\n  \
         def daGroupHeads(xs, cmp, ordEq) =\n    \
         xs.foldl([], (out, x) =>\n      \
         if (out.length() == 0) out.append(x)\n      \
         else if (cmp(out[out.length() - 1], x) == ordEq) out\n      \
         else out.append(x))\n\n",
    )
}

/// `x < y` in Daml's builtin order on values of type `t`, as a Quint
/// expression (issue #74). The order is Daml-LF's generic one, which
/// `GenMap` keys use (`svalue/Ordering.scala` in digital-asset/canton,
/// community/daml-lf/interpreter, read 2026-12-17): numbers, dates and
/// times by value; Text by code point and Party by UTF-16 unit (the same on ASCII
/// party ids), both by
/// `STR_RANK`; `False < True`; records field by field in declaration
/// order; variants and enums by constructor rank, then argument;
/// `None < Some`. Contract ids, lists, maps and recursive types have no
/// order here.
fn key_lt(ty: &Types, fresh: &dyn Fn(&str) -> String, t: &QTy, x: &str, y: &str, depth: u32) -> Result<String, String> {
    if depth > 12 {
        return Err("the key order of a map: a key type nested too deeply".into());
    }
    Ok(match t {
        QTy::Int | QTy::Num | QTy::Time => format!("({x} < {y})"),
        QTy::Str => format!("(STR_RANK.get({x}) < STR_RANK.get({y}))"),
        QTy::Bool => format!("(not({x}) and {y})"),
        QTy::Unit => "false".into(),
        QTy::Rec(fs) => {
            let mut out = "false".to_string();
            for (n, ft) in fs.iter().rev() {
                let f = fname(n);
                let (xf, yf) = (format!("{x}.{f}"), format!("{y}.{f}"));
                let lt = key_lt(ty, fresh, ft, &xf, &yf, depth + 1)?;
                out = if out == "false" { lt } else { format!("({lt} or ({xf} == {yf} and {out}))") };
            }
            out
        }
        QTy::Opt(a) => {
            let (u, v) = (fresh("u"), fresh("w"));
            let lt = key_lt(ty, fresh, a, &u, &v, depth + 1)?;
            format!("({x}.size() < {y}.size() or {x}.exists({u} => {y}.exists({v} => {lt})))")
        }
        QTy::Named(i, args) => {
            let ctors: Vec<(String, QTy)> = {
                let d = ty.decl(*i);
                let sub: HashMap<String, QTy> = d.params.iter().cloned().zip(args.iter().cloned()).collect();
                d.ctors.iter().map(|(c, ct)| (ty.ctor(*i, c), subst(ct, &sub))).collect()
            };
            let rank = |v: &str| {
                let arms: Vec<String> = ctors
                    .iter()
                    .enumerate()
                    .map(|(r, (c, ct))| if *ct == QTy::Unit { format!("| {c} => {r}") } else { format!("| {c}(_) => {r}") })
                    .collect();
                format!("(match {v} {{ {} }})", arms.join(" "))
            };
            let by_rank = format!("({} < {})", rank(x), rank(y));
            if ctors.iter().all(|(_, ct)| *ct == QTy::Unit) {
                by_rank
            } else {
                let mut arms = Vec::new();
                for (c, ct) in &ctors {
                    if *ct == QTy::Unit {
                        arms.push(format!("| {c} => false"));
                    } else {
                        let (u, v) = (fresh("u"), fresh("w"));
                        let lt = key_lt(ty, fresh, ct, &u, &v, depth + 1)?;
                        arms.push(format!("| {c}({u}) => (match {y} {{ | {c}({v}) => {lt} | _ => false }})"));
                    }
                }
                format!("({by_rank} or (match {x} {{ {} }}))", arms.join(" "))
            }
        }
        QTy::Cid(_) => {
            return Err("the key order of a map: Daml orders contract ids by an encoding the model does not have".into())
        }
        QTy::List(_) => return Err("the key order of a map with list keys".into()),
        QTy::Map(..) => return Err("the key order of a map with map keys".into()),
        QTy::Var(_) => return Err("the key order of a map whose key type is generic".into()),
        QTy::Abstract(n) => return Err(format!("the key order of a map with keys of the recursive type {n}")),
    })
}

/// The Quint helpers that list a map's keys, values or entries in Daml's
/// key order (issue #74), given `lt`, Daml's `<` on the key type
/// (`Ev::key_lt`). Every key of a map is distinct, so inserting each into
/// the list sorted so far gives one list whatever order Quint folds the set
/// in. Each helper folds the keys itself rather than calling `daMapKeys`:
/// Quint infers a pure effect for the map of a `def` that passes it on to
/// another `def`, and the map reads the state.
fn map_helpers() -> String {
    let keys = "m.keys().fold([], (acc, k) => acc.select(j => lt(j, k)).append(k).concat(acc.select(j => not(lt(j, k)))))";
    format!(
        "  // A map's keys, values and entries in Daml's key order.\n  \
         def daMapKeys(m, lt) = {keys}\n  \
         def daMapValues(m, lt) = {keys}.foldl([], (vs, k) => vs.append(m.get(k)))\n  \
         def daMapEntries(m, lt) = {keys}.foldl([], (vs, k) => vs.append({{ key: k, value: m.get(k) }}))\n  \
         def daMapPairs(m, lt) = {keys}.foldl([], (vs, k) => vs.append({{ {f1}: k, {f2}: m.get(k) }}))\n\n",
        f1 = fname("_1"),
        f2 = fname("_2")
    )
}

/// Whether `s`, the text after an opening parenthesis, closes it with its
/// last character. Quint string literals hold no `"` (see `quote`), so a
/// parenthesis inside one is skipped by tracking the quotes.
fn closes_at_end(s: &str) -> bool {
    let mut depth = 1usize;
    let mut in_str = false;
    for (i, c) in s.char_indices() {
        match c {
            '"' => in_str = !in_str,
            '(' if !in_str => depth += 1,
            ')' if !in_str => {
                depth -= 1;
                if depth == 0 {
                    return i + 1 == s.len();
                }
            }
            _ => {}
        }
    }
    false
}

/// `daMapPairs(m, lt)` when `a` is `daMapKeys(m, lt)` and `b` is
/// `daMapValues(m, lt)` of the same map, each call the whole expression
/// (not the start of a longer one such as `daMapKeys(m, lt).concat(xs)`).
fn map_pairs(a: &str, b: &str) -> Option<String> {
    let inner = a.strip_prefix("daMapKeys(")?;
    if b.strip_prefix("daMapValues(")? != inner || !closes_at_end(inner) {
        return None;
    }
    Some(format!("daMapPairs({inner}"))
}

/// `STR_RANK`: every string of the model, numbered in Daml's order (issue
/// #70): the module's literals (`PARTIES` among them) and, with `STR_CHARS`,
/// their code points (#71). Quint cannot order strings, but a model holds
/// no other string: Quint builds none, and the evaluator drops text built
/// from symbolic values. Daml orders Text
/// by code point (`Utf8.Ordering`, digital-asset/canton,
/// community/daml-lf/data/src/main/scala/com/digitalasset/daml/lf/data/Utf8.scala,
/// read 2026-12-17), as Rust orders `str` (by UTF-8 bytes), and Party by
/// UTF-16 unit (`SParty` in speedy/svalue/Ordering.scala, same date), which
/// is the same on ASCII party ids.
fn str_rank(strs: &std::collections::BTreeSet<String>) -> String {
    let entries: Vec<String> = strs.iter().enumerate().map(|(i, t)| format!("{} -> {i}", quote(t))).collect();
    format!(
        "  // Every string of the model, ranked in Daml's order.\n  \
         pure val STR_RANK: str -> int = Map({})\n\n",
        entries.join(", ")
    )
}

/// The string tables a module uses: `STR_SPLIT` (issue #117), `splitOn`'s
/// pieces of every string of the model that holds a separator the module
/// splits on; `STR_CHARS` (issue #71), every string of the model with the
/// list of its code points, each a text, as EXPLODE_TEXT returns them; and
/// `STR_RANK`. The pieces and the code points are strings of the model too,
/// so `STR_RANK` ranks them and `STR_CHARS` lists them; a piece that holds
/// another separator is split again, until no new piece appears (each is
/// shorter than the string it came from, so this ends).
/// EXPLODE_TEXT splits a text into its code points (`Utf8.explode`,
/// digital-asset/canton,
/// community/daml-lf/data/src/main/scala/com/digitalasset/daml/lf/data/Utf8.scala,
/// read 2026-12-17), as Rust's `chars` does.
fn str_tables(module: &str) -> String {
    let chars = module.contains("STR_CHARS");
    let split = module.contains("strSplit(");
    if !chars && !split && !module.contains("STR_RANK") {
        return String::new();
    }
    let mut strs = string_literals(module);
    let mut out = String::new();
    if split {
        let seps = split_seps(module);
        let mut table: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
        loop {
            let mut new = Vec::new();
            for sep in &seps {
                for t in &strs {
                    if t.contains(sep.as_str()) && !table.contains_key(&(sep.clone(), t.clone())) {
                        let pieces: Vec<String> = t.split(sep.as_str()).map(String::from).collect();
                        new.extend(pieces.iter().cloned());
                        table.insert((sep.clone(), t.clone()), pieces);
                    }
                }
            }
            let before = strs.len();
            strs.extend(new);
            if strs.len() == before {
                break;
            }
        }
        let entries: Vec<String> = table
            .iter()
            .map(|((sep, t), ps)| {
                let ps: Vec<String> = ps.iter().map(|x| quote(x)).collect();
                format!("({}, {}) -> [{}]", quote(sep), quote(t), ps.join(", "))
            })
            .collect();
        // `strSplit` gives the table's pieces, and a string without the
        // separator whole, as Daml does. Every string of the model is a
        // literal of the module, a piece (added by this loop) or a code
        // point (added below). A code point holds a separator only if it is
        // a one-character separator, itself a literal of the module
        // (`strSplit("…"`), so the table covers each one that holds the
        // separator. A string outside the table is returned whole, not
        // stopped on as `STR_CHARS.get` would be.
        let _ = write!(
            out,
            "  // DA.Text.splitOn on every string of the model that holds the separator.\n  \
             pure val STR_SPLIT: (str, str) -> List[str] = Map({})\n  \
             pure def strSplit(sep: str, t: str): List[str] =\n    \
             if (STR_SPLIT.keys().contains((sep, t))) STR_SPLIT.get((sep, t)) else [t]\n\n",
            entries.join(", ")
        );
    }
    if chars {
        let cs: Vec<String> = strs.iter().flat_map(|t| t.chars().map(|c| c.to_string())).collect();
        strs.extend(cs);
    }
    if chars {
        let entries: Vec<String> = strs
            .iter()
            .map(|t| {
                let cs: Vec<String> = t.chars().map(|c| quote(&c.to_string())).collect();
                format!("{} -> [{}]", quote(t), cs.join(", "))
            })
            .collect();
        let _ = write!(
            out,
            "  // Every string of the model with its code points (EXPLODE_TEXT).\n  \
             pure val STR_CHARS: str -> List[str] = Map({})\n\n",
            entries.join(", ")
        );
    }
    if module.contains("STR_RANK") {
        out.push_str(&str_rank(&strs));
    }
    out
}

/// The separators of `strSplit` calls in a module: the literal after each
/// `strSplit(`. `quote` writes no `"` inside a literal, so the next `"` ends
/// it.
fn split_seps(module: &str) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for (i, _) in module.match_indices("strSplit(\"") {
        let rest = &module[i + "strSplit(\"".len()..];
        if let Some(end) = rest.find('"') {
            out.insert(unquote(&rest[..end]));
        }
    }
    out.into_iter().collect()
}

/// The texts behind the string literals of Quint text (`unquote`), sorted
/// and without duplicates; `//` and `/* */` comments are skipped.
fn string_literals(text: &str) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    let mut cs = text.chars().peekable();
    while let Some(c) = cs.next() {
        match c {
            '/' if cs.peek() == Some(&'/') => {
                for c in cs.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '/' if cs.peek() == Some(&'*') => {
                cs.next();
                let mut star = false;
                for c in cs.by_ref() {
                    if star && c == '/' {
                        break;
                    }
                    star = c == '*';
                }
            }
            '"' => {
                let mut lit = String::new();
                for c in cs.by_ref() {
                    if c == '"' {
                        break;
                    }
                    lit.push(c);
                }
                out.insert(unquote(&lit));
            }
            _ => {}
        }
    }
    out
}

/// Whether a Daml-LF type names a type variable, in any argument; yes for
/// the forms the model never translates (structs, foralls, synonyms).
fn lf_has_var(p: P, t: &lf::Type) -> bool {
    use lf::r#type::Sum as T;
    match p.ty(t).sum.as_ref() {
        Some(T::Var(_)) => true,
        Some(T::Builtin(b)) => b.args.iter().any(|a| lf_has_var(p, a)),
        Some(T::Con(c)) => c.args.iter().any(|a| lf_has_var(p, a)),
        Some(T::Tapp(a)) => {
            a.lhs.as_deref().is_some_and(|l| lf_has_var(p, l)) || a.rhs.as_deref().is_some_and(|r| lf_has_var(p, r))
        }
        _ => true,
    }
}

/// How `<`, `<=`, `>` and `>=` order the values of a type (issue #95).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Order {
    /// Int64, Numeric, Date and Timestamp: Quint ints, which Quint orders.
    Int,
    /// Party and Text: Quint strings, ranked by `STR_RANK`.
    Text,
    /// Any other type, a type variable included: only concrete values are
    /// compared.
    Other,
}

/// How a comparison at the Daml-LF type `t` orders its operands. A type
/// variable is `Other`: no comparison in Splice's 34 packages, nor in the
/// fixtures, is at one (checked for #95), so the evaluator does not look up
/// what it is bound to, and keeps only concrete results.
fn order(p: P, t: &lf::Type) -> Order {
    use lf::r#type::Sum as T;
    use lf::BuiltinType as B;
    let mut head = p.ty(t);
    // `Numeric n` is the builtin applied to a scale.
    while let Some(T::Tapp(a)) = head.sum.as_ref() {
        match a.lhs.as_deref() {
            Some(l) => head = p.ty(l),
            None => return Order::Other,
        }
    }
    match head.sum.as_ref() {
        Some(T::Builtin(b)) => match B::try_from(b.builtin) {
            Ok(B::Int64 | B::Numeric | B::Date | B::Timestamp) => Order::Int,
            Ok(B::Party | B::Text) => Order::Text,
            _ => Order::Other,
        },
        _ => Order::Other,
    }
}

/// `q * e`, leaving out a factor of 1.
fn rescale(q: String, e: i128) -> String {
    if e == 1 {
        q
    } else {
        format!("({q} * {e})")
    }
}

/// Whether `q` mentions a type variable.
fn has_var(q: &QTy) -> bool {
    match q {
        QTy::Var(_) => true,
        QTy::Rec(fs) => fs.iter().any(|(_, t)| has_var(t)),
        QTy::Opt(a) | QTy::List(a) => has_var(a),
        QTy::Map(k, v) => has_var(k) || has_var(v),
        QTy::Named(_, args) => args.iter().any(has_var),
        _ => false,
    }
}

/// DA.List functions that sort or deduplicate (see `V::Sorting`).
fn is_sorting(key: &Key) -> bool {
    key.1 == "DA.List"
        && [
            "sort",
            "sortBy",
            "sortOn",
            "dedup",
            "dedupBy",
            "dedupOn",
            "dedupSort",
            "dedupSortBy",
            "unique",
            "uniqueBy",
            "uniqueOn",
        ]
        .contains(&key.2.as_str())
}

/// daml-stdlib functions that `Ev::native` summarises (see `V::Native`).
/// `DA.Text.splitOn` (issue #117) runs, as written, an explode, a search for
/// the separator and an implode of each piece; on a text the model does not
/// know the implode is a concatenation Quint cannot write.
/// `zip` is how `DA.Map.toList` lists a map's entries (`toList x = zip (keys
/// x) (values x)`, digital-asset/daml, sdk/compiler/damlc/daml-stdlib-src/
/// DA/Map.daml, read 2026-12-17 as decoded from Splice's daml-stdlib); run as Daml's
/// definition over a map of unknown size, it exhausted the evaluation budget
/// of Splice choices (issue #34) or stopped at its `fail1` branch (#78).
fn native_name(key: &Key) -> Option<&'static str> {
    match (key.1.as_str(), key.2.as_str()) {
        ("DA.Internal.Prelude", "zip") => Some("zip"),
        ("DA.Text", "splitOn") => Some("splitOn"),
        _ => None,
    }
}

/// The arity of a definition's declared type; a `V::Native` function is
/// summarised only at the arity of daml-stdlib's own (`zip` takes 2), so a
/// package's own function of the same module and name but another type runs
/// as written.
fn native_arity(p: P, def: &lf::DefValue) -> usize {
    def.name_with_type.as_ref().and_then(|n| n.r#type.as_ref()).map_or(0, |t| arity_of(p, t))
}

/// The number of value arguments of a function type (after any foralls).
fn arity_of(p: P, t: &lf::Type) -> usize {
    use lf::r#type::Sum as T;
    match p.ty(t).sum.as_ref() {
        Some(T::Forall(f)) => f.body.as_deref().map_or(0, |b| arity_of(p, b)),
        Some(T::Builtin(b)) if b.builtin == lf::BuiltinType::Arrow as i32 && b.args.len() == 2 => {
            1 + arity_of(p, &b.args[1])
        }
        Some(T::Tapp(a)) => {
            // ((->) x) y
            match (a.lhs.as_deref().map(|l| p.ty(l)), a.rhs.as_deref()) {
                (Some(l), Some(r)) => match l.sum.as_ref() {
                    Some(T::Tapp(inner)) => {
                        match inner.lhs.as_deref().map(|x| p.ty(x).sum.as_ref()) {
                            Some(Some(T::Builtin(b)))
                                if b.builtin == lf::BuiltinType::Arrow as i32 =>
                            {
                                1 + arity_of(p, r)
                            }
                            _ => 0,
                        }
                    }
                    _ => 0,
                },
                _ => 0,
            }
        }
        _ => 0,
    }
}

/// Why an action is dropped that sorts or deduplicates a list of unknown
/// length while its sort helpers are off (`Ev::no_sort`).
const SORT_UNKNOWN: &str = "sorting or deduplicating a list of unknown length";

/// Why an action is dropped that explodes a symbolic text while the
/// `STR_CHARS` lookup is off (`Ev::no_sort`), as before issue #71.
const EXPLODE_UNKNOWN: &str = "builtin EXPLODE_TEXT";

/// The result of an action translated again without the sort helpers,
/// after `first`, the helpers' result, met a limit (#70). When the
/// retry only stops at the sort, the limit is what keeps the action out,
/// so the report names it (#77). The sort may also stop a loop over the
/// sorted list, whose reason ends with the sort's in brackets. The same
/// holds for an exploded text (#71).
fn after_unsorted<T>(first: Option<String>, res: Result<T, String>) -> Result<T, String> {
    let helper = |e: &str| {
        [SORT_UNKNOWN, EXPLODE_UNKNOWN].iter().any(|h| e == *h || e.ends_with(&format!("({h})")))
    };
    match (first, res) {
        (Some(limit), Err(e)) if helper(&e) => Err(limit),
        (_, res) => res,
    }
}

/// The evaluation budget's message (`is_limit`'s first case).
const BUDGET: &str = "evaluation budget exhausted";

/// Reasons that are limits of the translation itself, not unknown values:
/// --any-value does not approximate these. Matched on the shape of each
/// message, not on a word anywhere in it, because some messages carry
/// identifiers from the DAR.
fn is_limit(why: &str) -> bool {
    why == "evaluation budget exhausted"
        || why == "expression too large"
        || why == "translation too large"
        || why == "unsupported type (too large)"
        || why == "list literal longer than 100"
        || why == "party list longer than 100"
        || (why.starts_with("more than ") && why.ends_with(" paths"))
        || why.ends_with(" not in the DAR")
        || (why.starts_with("unsupported type (") && why.ends_with(" not in the DAR)"))
        || why.ends_with(" is not modelled")
        || why.ends_with(&format!(" is not modelled (import stopped after {IMPORT_ROUNDS} rounds)"))
        || why.starts_with("template not modelled")
        || why.starts_with("no modelled template implements ")
        || why.contains(" does not implement ")
}

/// The escape character of `quote` (issue #73), from Unicode's private
/// use area.
const QESC: char = '\u{E000}';

/// A Daml text as a Quint string literal. Quint strings have no escapes: a
/// backslash is an ordinary character, and a double quote always ends the
/// literal (checked with Quint 0.35's parser). So a `"` is written as
/// `QESC` followed by U+E001, and `QESC` itself is doubled: two texts are
/// equal exactly when their literals are, and `unquote` gives the text back.
fn quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            QESC => out.extend([QESC, QESC]),
            '"' => out.extend([QESC, '\u{E001}']),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The text behind the body of a literal `quote` wrote. Only such bodies reach it
/// (`string_literals` reads the module `quote` built), so it does not reject other
/// input: a lone U+E000 at the end, or U+E000 before any other character, never occurs.
fn unquote(lit: &str) -> String {
    let mut out = String::new();
    let mut cs = lit.chars();
    while let Some(c) = cs.next() {
        match (c, c == QESC) {
            (_, true) => match cs.next() {
                Some('\u{E001}') => out.push('"'),
                Some(d) => {
                    debug_assert!(d == QESC, "unquote: U+E000 before {d:?} is not from quote");
                    out.push(d)
                }
                None => {
                    debug_assert!(false, "unquote: lone U+E000 is not from quote");
                    out.push(QESC)
                }
            },
            (c, false) => out.push(c),
        }
    }
    out
}

fn arity(b: BF) -> Option<usize> {
    Some(match b {
        BF::GenmapEmpty | BF::TextmapEmpty => 0,
        BF::Error
        | BF::CoerceContractId
        | BF::TextmapToList
        | BF::TextToParty
        | BF::PartyToText
        | BF::Int64ToText
        | BF::NumericToInt64
        | BF::TimestampToUnixMicroseconds
        | BF::UnixMicrosecondsToTimestamp
        | BF::DateToUnixDays
        | BF::UnixDaysToDate
        | BF::GenmapSize
        | BF::TextmapSize
        | BF::ExplodeText
        | BF::ImplodeText => 1,
        BF::Trace
        | BF::Equal
        | BF::Less
        | BF::LessEq
        | BF::Greater
        | BF::GreaterEq
        | BF::AddInt64
        | BF::SubInt64
        | BF::MulInt64
        | BF::DivInt64
        | BF::ModInt64
        | BF::AddNumeric
        | BF::SubNumeric
        | BF::CastNumeric
        | BF::Int64ToNumeric
        | BF::RoundNumeric
        | BF::AppendText
        // The key type (`V::Ty`, from the `TyApp`), then the map.
        | BF::GenmapKeys
        | BF::GenmapValues
        | BF::GenmapLookup
        | BF::GenmapDelete
        | BF::TextmapLookup
        | BF::TextmapDelete => 2,
        // MUL/DIV_NUMERIC take the result scale as a first argument.
        BF::FailWithStatus => 4,
        BF::MulNumeric
        | BF::DivNumeric
        | BF::Foldl
        | BF::Foldr
        | BF::EqualList
        | BF::GenmapInsert
        | BF::TextmapInsert => 3,
        _ => return None,
    })
}

// ---------------------------------------------------------------- types

/// A Daml-LF type as the model represents it.
#[derive(Clone, PartialEq, Debug)]
enum QTy {
    /// Party and Text.
    Str,
    /// Int64.
    Int,
    /// Numeric, as a fixed-point int (see `NUM_SCALE`).
    Num,
    /// Timestamp and Date, as an int (microseconds or days).
    Time,
    Bool,
    Unit,
    /// Contract id of the template with this key, if known.
    Cid(Option<Key>),
    /// A record (Daml records are translated structurally).
    Rec(Vec<(String, QTy)>),
    /// `Optional a`, as a set with at most one element.
    Opt(Box<QTy>),
    List(Box<QTy>),
    /// `GenMap k v` and `TextMap v`.
    Map(Box<QTy>, Box<QTy>),
    /// A variant or enum: index into `Types::decls`, with type arguments.
    Named(usize, Vec<QTy>),
    /// A type parameter of a generic variant.
    Var(String),
    /// A recursive data type below its one unfolded level (issue #113), or
    /// a recursive record: one placeholder value. A choice that inspects it,
    /// builds a value holding it, or compares values holding it is not
    /// translated (approximated with --any-value).
    Abstract(String),
}

/// A Daml variant or enum, as a Quint sum type.
struct Decl {
    name: String,
    params: Vec<String>,
    /// Daml constructor name and argument type (`Unit` for none).
    ctors: Vec<(String, QTy)>,
}

#[derive(Default)]
struct Types {
    /// `None` while the declaration is being translated (recursion check).
    decls: Vec<Option<Decl>>,
    by_key: HashMap<Key, Result<usize, String>>,
    /// Names Quint types may not take (template record types).
    reserved: Vec<String>,
    uses_time: bool,
    recursive: HashMap<Key, bool>,
    /// Recursive variants whose constructors are being translated: inside
    /// them the type is `Abstract` (unfolded one level, issue #113).
    unfolding: std::collections::HashSet<Key>,
}

impl Types {
    /// The recursive type whose placeholder a value of type `t` can hold,
    /// looking through the constructors of the variants it names (issue
    /// #113). Two such values can differ in Daml where the model holds the
    /// same placeholder, so Quint's `==` cannot decide them.
    fn placeholder(&self, t: &QTy) -> Option<String> {
        fn go(ty: &Types, t: &QTy, seen: &mut std::collections::HashSet<usize>) -> Option<String> {
            match t {
                QTy::Abstract(n) => Some(n.clone()),
                QTy::List(x) | QTy::Opt(x) => go(ty, x, seen),
                QTy::Map(k, v) => go(ty, k, seen).or_else(|| go(ty, v, seen)),
                QTy::Rec(fs) => fs.iter().find_map(|(_, t)| go(ty, t, seen)),
                QTy::Named(i, args) => args.iter().find_map(|t| go(ty, t, seen)).or_else(|| {
                    if !seen.insert(*i) {
                        return None;
                    }
                    let d = ty.decls.get(*i)?.as_ref()?;
                    d.ctors.iter().find_map(|(_, t)| go(ty, t, seen))
                }),
                _ => None,
            }
        }
        go(self, t, &mut Default::default())
    }

    fn decl(&self, i: usize) -> &Decl {
        self.decls[i].as_ref().expect("declaration in progress")
    }

    fn ctor(&self, i: usize, con: &str) -> String {
        format!("{}_{}", self.decl(i).name, ident(con))
    }

    fn render(&self, q: &QTy) -> String {
        match q {
            QTy::Str | QTy::Abstract(_) => "str".into(),
            QTy::Int | QTy::Num | QTy::Time | QTy::Cid(_) => "int".into(),
            QTy::Bool => "bool".into(),
            QTy::Unit => "()".into(),
            QTy::Rec(fs) => format!(
                "{{ {} }}",
                fs.iter()
                    .map(|(n, t)| format!("{}: {}", fname(n), self.render(t)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            QTy::Opt(a) => format!("Set[{}]", self.render(a)),
            QTy::List(a) => format!("List[{}]", self.render(a)),
            QTy::Map(k, v) => format!("({} -> {})", self.render(k), self.render(v)),
            QTy::Named(i, args) if args.is_empty() => self.decl(*i).name.clone(),
            QTy::Named(i, args) => format!(
                "{}[{}]",
                self.decl(*i).name,
                args.iter()
                    .map(|a| self.render(a))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            QTy::Var(v) => v.clone(),
        }
    }

    fn declarations(&self) -> String {
        let mut s = String::new();
        for d in self.decls.iter().flatten() {
            let params = if d.params.is_empty() {
                String::new()
            } else {
                format!("[{}]", d.params.join(", "))
            };
            let ctors: Vec<String> = d
                .ctors
                .iter()
                .map(|(c, t)| {
                    let n = format!("{}_{}", d.name, ident(c));
                    if *t == QTy::Unit {
                        n
                    } else {
                        format!("{n}({})", self.render(t))
                    }
                })
                .collect();
            let _ = writeln!(s, "  type {}{params} = | {}", d.name, ctors.join(" | "));
        }
        s
    }
}

/// Largest translated type, in nodes.
const MAX_TYPE: usize = 400;

fn qty_size(q: &QTy) -> usize {
    1 + match q {
        QTy::Rec(fs) => fs.iter().map(|(_, t)| qty_size(t)).sum(),
        QTy::Opt(a) | QTy::List(a) => qty_size(a),
        QTy::Map(k, v) => qty_size(k) + qty_size(v),
        QTy::Named(_, args) => args.iter().map(qty_size).sum(),
        _ => 0,
    }
}

fn subst(q: &QTy, sub: &HashMap<String, QTy>) -> QTy {
    match q {
        QTy::Var(v) => sub.get(v).cloned().unwrap_or_else(|| q.clone()),
        QTy::Rec(fs) => QTy::Rec(fs.iter().map(|(n, t)| (n.clone(), subst(t, sub))).collect()),
        QTy::Opt(a) => QTy::Opt(Box::new(subst(a, sub))),
        QTy::List(a) => QTy::List(Box::new(subst(a, sub))),
        QTy::Map(k, v) => QTy::Map(Box::new(subst(k, sub)), Box::new(subst(v, sub))),
        QTy::Named(i, args) => QTy::Named(*i, args.iter().map(|a| subst(a, sub)).collect()),
        _ => q.clone(),
    }
}

/// Quint type variables must be lower-case identifiers.
fn tyvar(s: &str) -> String {
    format!("t_{}", ident(s))
}

impl<'w, 'a> Ev<'w, 'a> {
    /// Translate a Daml-LF type. `sub` maps the type parameters in scope.
    fn qty(
        &self,
        p: P<'a>,
        t: &'a lf::Type,
        sub: &HashMap<String, QTy>,
        depth: u32,
    ) -> Result<QTy, String> {
        use lf::r#type::Sum as T;
        if depth > 12 {
            return Err("unsupported type (nested too deeply)".into());
        }
        // Flatten the application spine.
        let mut args: Vec<&'a lf::Type> = Vec::new();
        let mut head = p.ty(t);
        while let Some(T::Tapp(a)) = head.sum.as_ref() {
            if let Some(r) = a.rhs.as_deref() {
                args.push(r);
            }
            match a.lhs.as_deref() {
                Some(l) => head = p.ty(l),
                None => return Err("unsupported type (empty application)".into()),
            }
        }
        args.reverse();
        let arg = |i: usize, all: &[&'a lf::Type]| -> Result<QTy, String> {
            match all.get(i) {
                Some(a) => self.qty(p, a, sub, depth + 1),
                None => Err("unsupported type (missing argument)".into()),
            }
        };
        match head.sum.as_ref() {
            Some(T::Builtin(b)) => {
                let all: Vec<&'a lf::Type> = b.args.iter().chain(args.iter().copied()).collect();
                let bt = lf::BuiltinType::try_from(b.builtin)
                    .map_err(|_| "unsupported type (unknown builtin)".to_string())?;
                use lf::BuiltinType as B;
                Ok(match bt {
                    B::Unit => QTy::Unit,
                    B::Bool => QTy::Bool,
                    B::Int64 => QTy::Int,
                    B::Numeric => match all.first().map(|a| p.ty(a).sum.as_ref()) {
                        Some(Some(T::Nat(n))) if *n > NUM_SCALE as i64 => {
                            return Err(format!(
                                "unsupported type (Numeric {n}: more than {NUM_SCALE} decimals)"
                            ))
                        }
                        _ => QTy::Num,
                    },
                    B::Date | B::Timestamp => {
                        self.types.borrow_mut().uses_time = true;
                        QTy::Time
                    }
                    B::Party | B::Text => QTy::Str,
                    B::ContractId => {
                        QTy::Cid(all.first().and_then(|a| match p.ty(a).sum.as_ref() {
                            Some(T::Con(c)) => Some(p.tycon(c.tycon.as_ref()).absolute(&p.id)),
                            _ => None,
                        }))
                    }
                    B::Optional => QTy::Opt(Box::new(arg(0, &all)?)),
                    B::List => QTy::List(Box::new(arg(0, &all)?)),
                    B::Textmap => QTy::Map(Box::new(QTy::Str), Box::new(arg(0, &all)?)),
                    B::Genmap => QTy::Map(Box::new(arg(0, &all)?), Box::new(arg(1, &all)?)),
                    other => return Err(format!("unsupported type ({})", other.as_str_name())),
                })
            }
            Some(T::Var(v)) if v.args.is_empty() && args.is_empty() => {
                let n = p.id(v.var_interned_str);
                Ok(sub.get(&n).cloned().unwrap_or_else(|| QTy::Var(tyvar(&n))))
            }
            Some(T::Con(c)) => {
                let key = p.tycon(c.tycon.as_ref()).absolute(&p.id);
                let all: Vec<&'a lf::Type> = c.args.iter().chain(args.iter().copied()).collect();
                let qargs = all
                    .iter()
                    .map(|a| self.qty(p, a, sub, depth + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                self.qty_con(&key, qargs, depth)
            }
            Some(T::Struct(_)) => Err("unsupported type (struct)".into()),
            Some(T::Forall(_)) => Err("unsupported type (forall)".into()),
            Some(T::Syn(_)) => Err("unsupported type (synonym)".into()),
            _ => Err("unsupported type".into()),
        }
    }

    /// Whether the data type can contain a value of itself.
    fn is_recursive(&self, key: &Key) -> bool {
        if let Some(r) = self.types.borrow().recursive.get(key) {
            return *r;
        }
        fn refs<'a>(p: P<'a>, t: &'a lf::Type, out: &mut Vec<Key>) {
            use lf::r#type::Sum as T;
            match p.ty(t).sum.as_ref() {
                Some(T::Con(c)) => {
                    out.push(p.tycon(c.tycon.as_ref()).absolute(&p.id));
                    c.args.iter().for_each(|a| refs(p, a, out));
                }
                Some(T::Builtin(b)) => b.args.iter().for_each(|a| refs(p, a, out)),
                Some(T::Tapp(a)) => {
                    a.lhs.iter().for_each(|x| refs(p, x, out));
                    a.rhs.iter().for_each(|x| refs(p, x, out));
                }
                Some(T::Struct(s)) => s
                    .fields
                    .iter()
                    .flat_map(|f| f.r#type.iter())
                    .for_each(|x| refs(p, x, out)),
                _ => {}
            }
        }
        let mut seen: Vec<Key> = Vec::new();
        let mut todo = vec![key.clone()];
        let mut rec = false;
        while let Some(k) = todo.pop() {
            let Some((owner, dt)) = self.w.data_type_by_key(&k) else {
                continue;
            };
            let mut out = Vec::new();
            use lf::def_data_type::DataCons as D;
            match dt.data_cons.as_ref() {
                Some(D::Record(f)) | Some(D::Variant(f)) => f
                    .fields
                    .iter()
                    .flat_map(|x| x.r#type.iter())
                    .for_each(|t| refs(owner, t, &mut out)),
                _ => {}
            }
            for r in out {
                if r == *key {
                    rec = true;
                }
                if !seen.contains(&r) {
                    seen.push(r.clone());
                    todo.push(r);
                }
            }
            if rec {
                break;
            }
        }
        self.types.borrow_mut().recursive.insert(key.clone(), rec);
        rec
    }

    fn qty_con(&self, key: &Key, args: Vec<QTy>, depth: u32) -> Result<QTy, String> {
        use lf::def_data_type::DataCons as D;
        if self.is_recursive(key) {
            let variant = matches!(
                self.w.data_type_by_key(key).and_then(|(_, dt)| dt.data_cons.as_ref()),
                Some(D::Variant(_))
            );
            if !variant || self.types.borrow().unfolding.contains(key) {
                return Ok(QTy::Abstract(ident(&key.2)));
            }
            let i = self.named(key)?;
            return Ok(QTy::Named(i, args));
        }
        let (owner, dt) = self
            .w
            .data_type_by_key(key)
            .ok_or_else(|| format!("unsupported type ({}:{} not in the DAR)", key.1, key.2))?;
        match dt.data_cons.as_ref() {
            Some(D::Record(r)) => {
                let params: Vec<String> = dt
                    .params
                    .iter()
                    .map(|v| owner.id(v.var_interned_str))
                    .collect();
                if params.len() != args.len() {
                    return Err("unsupported type (partially applied)".into());
                }
                let sub: HashMap<String, QTy> = params.into_iter().zip(args).collect();
                let mut fs = Vec::new();
                for f in &r.fields {
                    let ft = f.r#type.as_ref().ok_or("field without type")?;
                    fs.push((
                        owner.id(f.field_interned_str),
                        self.qty(owner, ft, &sub, depth + 1)?,
                    ));
                }
                let r = if fs.is_empty() {
                    QTy::Unit
                } else {
                    QTy::Rec(fs)
                };
                if qty_size(&r) > MAX_TYPE {
                    return Err("unsupported type (too large)".into());
                }
                Ok(r)
            }
            Some(D::Variant(_)) | Some(D::Enum(_)) => {
                let i = self.named(key)?;
                Ok(QTy::Named(i, args))
            }
            Some(D::Interface(_)) => Err("unsupported type (interface)".into()),
            None => Err("unsupported type (no constructors)".into()),
        }
    }

    /// The Quint sum type for a Daml variant or enum, declared on first use.
    fn named(&self, key: &Key) -> Result<usize, String> {
        use lf::def_data_type::DataCons as D;
        if let Some(r) = self.types.borrow().by_key.get(key) {
            return match r {
                Ok(i) if self.types.borrow().decls[*i].is_none() => {
                    Err("unsupported type (recursive variant)".into())
                }
                r => r.clone(),
            };
        }
        let (owner, dt) = self
            .w
            .data_type_by_key(key)
            .ok_or_else(|| format!("unsupported type ({}:{} not in the DAR)", key.1, key.2))?;
        let i = {
            let mut ty = self.types.borrow_mut();
            ty.decls.push(None);
            let i = ty.decls.len() - 1;
            ty.by_key.insert(key.clone(), Ok(i));
            i
        };
        let params: Vec<String> = dt
            .params
            .iter()
            .map(|v| owner.id(v.var_interned_str))
            .collect();
        let sub: HashMap<String, QTy> = params
            .iter()
            .map(|n| (n.clone(), QTy::Var(tyvar(n))))
            .collect();
        let rec = self.is_recursive(key);
        if rec {
            self.types.borrow_mut().unfolding.insert(key.clone());
        }
        let ctors: Result<Vec<(String, QTy)>, String> = match dt.data_cons.as_ref() {
            Some(D::Variant(v)) => v
                .fields
                .iter()
                .map(|f| {
                    let ft = f.r#type.as_ref().ok_or("constructor without type")?;
                    Ok((
                        owner.id(f.field_interned_str),
                        self.qty(owner, ft, &sub, 1)?,
                    ))
                })
                .collect(),
            Some(D::Enum(e)) => Ok(e
                .constructors_interned_str
                .iter()
                .map(|c| (owner.id(*c), QTy::Unit))
                .collect()),
            _ => Err("not a variant".into()),
        };
        let mut ty = self.types.borrow_mut();
        if rec {
            ty.unfolding.remove(key);
        }
        match ctors {
            Ok(ctors) => {
                let base = ident(key.2.rsplit('.').next().unwrap_or(&key.2));
                let mut name = base.clone();
                let mut k = 1;
                while ty.reserved.contains(&name)
                    || ty.decls.iter().flatten().any(|d| d.name == name)
                {
                    k += 1;
                    name = format!("{base}{k}");
                }
                ty.decls[i] = Some(Decl {
                    name,
                    params: params.iter().map(|n| tyvar(n)).collect(),
                    ctors,
                });
                Ok(i)
            }
            Err(e) => {
                // Leave the slot empty but never render it.
                ty.by_key.insert(key.clone(), Err(e.clone()));
                ty.decls[i] = None;
                Err(e)
            }
        }
    }
}

/// Whether a type holds a recursive type's placeholder.
fn has_abstract(t: &QTy) -> bool {
    match t {
        QTy::Abstract(_) => true,
        QTy::List(x) | QTy::Opt(x) => has_abstract(x),
        QTy::Map(k, v) => has_abstract(k) || has_abstract(v),
        QTy::Rec(fs) => fs.iter().any(|(_, t)| has_abstract(t)),
        QTy::Named(_, args) => args.iter().any(has_abstract),
        _ => false,
    }
}

// ------------------------------------------------------------ evaluator

struct Ev<'w, 'a> {
    w: &'w World<'a>,
    fuel: Cell<u64>,
    globals: RefCell<HashMap<Key, Th<'a>>>,
    types: RefCell<Types>,
    /// Set when the current action reads the ledger time.
    uses_now: Cell<bool>,
    /// --any-value: a `case` on a value the evaluator cannot compute takes
    /// any of its alternatives, picked by fresh nondeterministic booleans.
    any_value: bool,
    /// Those booleans, declared at the top of the current action.
    any_bools: RefCell<Vec<String>>,
    /// Write update loops over symbolic lists as Quint folds (issue #57);
    /// false is `--no-fold`.
    fold_loops: bool,
    /// Why the current action was approximated.
    approx: RefCell<Vec<String>>,
    /// Set when the current action left out paths with lists longer than
    /// the list bounds in `lists` (a bounded, under-approximating translation).
    bounded: Cell<bool>,
    fresh: Cell<u32>,
    /// How many `any_alt` calls are evaluating their alternatives right
    /// now, one inside another (see `MAX_ANY_DEPTH`).
    any_depth: Cell<usize>,
    /// The list bounds (`--max-list`).
    lists: ListBounds,
    /// The reasons of the unknown lists `fold_unknown` is folding right
    /// now, one inside another.
    unknown_folds: RefCell<Vec<String>>,
    /// How many sort comparators `sort_q` is translating right now, one
    /// inside another: an ordering of parties or text uses `STR_RANK` there.
    in_cmp: Cell<u32>,
    /// Set once a sort helper is used: the helpers are written into the
    /// module then.
    helpers: Cell<bool>,
    /// Issue #104: whether calls of functions outside the SDK packages become
    /// calls of Quint `pure def`s (false is `--no-defs`).
    defs: bool,
    /// Tests only: write every call it can as a def, the SDK's, class
    /// methods' and short ones included (`--all-defs`).
    all_defs: bool,
    /// Each function and instantiation tried as a `pure def` (see
    /// `pure_def`): its def's name, or `None` when its body cannot be one.
    pd_memo: RefCell<HashMap<String, Option<String>>>,
    /// The defs whose bodies are being evaluated now, one inside another:
    /// a recursive call is inlined.
    pd_busy: RefCell<HashSet<String>>,
    /// The defs, as Quint, written into the module.
    pd_text: RefCell<Vec<String>>,
    /// The number of the next def's name.
    pd_next: Cell<usize>,
    /// What failed def attempts may still give back to this action's
    /// budget: at most one more `FUEL`, so trying never more than doubles
    /// an action's work.
    pd_refund: Cell<u64>,
    /// Set when the current action called a sort helper.
    sorted: Cell<bool>,
    /// Set when the current action looked up a symbolic text's code points
    /// in `STR_CHARS` (issue #71).
    exploded: Cell<bool>,
    /// Daml's `<` on each map key type the model lists keys of (issue #74),
    /// by number: the type and the Quint comparison of `a` and `b`. The
    /// map helpers and these are written into the module when not empty.
    key_lts: RefCell<BTreeMap<usize, (String, String)>>,
    /// Set while an action is translated again after its sorting, or its
    /// exploded text, made it meet a limit: sorting then works as before
    /// issue #70, and EXPLODE_TEXT of a symbolic text as before #71.
    no_sort: Cell<bool>,
    /// `needs_types` of each type abstraction (by address) and each global.
    ty_needs: RefCell<HashMap<usize, bool>>,
    ty_needs_global: RefCell<HashMap<Key, bool>>,
    /// Issue #34: list fields of the current action's stored contracts that
    /// their template's `ensure` makes empty, as Quint (`x3.a.b`). Every
    /// contract on the ledger satisfies its `ensure`, so a projection that
    /// names one of them is `[]`.
    known_nil: RefCell<HashSet<String>>,
}

impl<'w, 'a> Ev<'w, 'a> {
    /// Whether the template implements the interface (directly).
    /// A contract id in `t` that no template in the loaded DARs can have:
    /// an unknown template, or an interface nothing implements. The model's
    /// domain for it is `Set(-1)` (see `domain`).
    fn dead_cid(&self, ty: &Types, t: &QTy) -> Option<String> {
        match t {
            QTy::Cid(None) => Some("a contract id of an unknown template".into()),
            QTy::Cid(Some(k)) => (self.w.template_by_key(k).is_none() && self.w.implementers_of(k).is_empty())
                .then(|| format!("a contract id of {}, which no template implements", k.2)),
            QTy::List(x) | QTy::Opt(x) => self.dead_cid(ty, x),
            QTy::Map(k, v) => self.dead_cid(ty, k).or_else(|| self.dead_cid(ty, v)),
            QTy::Rec(fs) => fs.iter().find_map(|(_, t)| self.dead_cid(ty, t)),
            QTy::Named(_, args) => args.iter().find_map(|t| self.dead_cid(ty, t)),
            _ => None,
        }
    }

    fn implements(&self, t: &Key, i: &Key) -> bool {
        self.w.template_by_key(t).is_some_and(|(owner, def)| {
            def.implements
                .iter()
                .any(|x| owner.tycon(x.interface.as_ref()).absolute(&owner.id) == *i)
        })
    }

    /// A method (or, with `None`, the view) of the interface instance of the
    /// template behind an interface value.
    fn instance(&self, v: V<'a>, i: &Key, method: Option<&str>) -> V<'a> {
        let V::Iface(k, payload) = v else {
            return V::Opaque("interface call on a symbolic value".into());
        };
        let Some((owner, def)) = self.w.template_by_key(&k) else {
            return V::Opaque(format!("template {} not in the DAR", k.2));
        };
        let Some(body) = def
            .implements
            .iter()
            .find(|x| owner.tycon(x.interface.as_ref()).absolute(&owner.id) == *i)
            .and_then(|x| x.body.as_ref())
        else {
            return V::Opaque(format!("{} does not implement {}", k.2, i.2));
        };
        let e = match method {
            None => body.view.as_ref(),
            Some(m) => body
                .methods
                .iter()
                .find(|x| owner.id(x.method_interned_name) == m)
                .and_then(|x| x.value.as_ref()),
        };
        let Some(e) = e else {
            return V::Opaque(format!("interface method {method:?} not found"));
        };
        let env = extend(&None, owner.id(def.param_interned_str), payload);
        self.eval(owner, &env, e)
    }

    /// The signatories (or observers) of the template behind an interface value.
    fn template_part(&self, v: V<'a>, sigs: bool) -> V<'a> {
        let V::Iface(k, payload) = v else {
            return V::Opaque("interface value expected".into());
        };
        let Some((owner, def)) = self.w.template_by_key(&k) else {
            return V::Opaque(format!("template {} not in the DAR", k.2));
        };
        let env = extend(&None, owner.id(def.param_interned_str), payload);
        match if sigs {
            def.signatories.as_ref()
        } else {
            def.observers.as_ref()
        } {
            Some(e) => self.eval(owner, &env, e),
            None => V::Nil,
        }
    }

    /// Whether `q` is already `lists.symbolic` tails into a symbolic list.
    fn depth_bounded(&self, q: &str) -> bool {
        let n = self.lists.symbolic;
        q.matches(".tail()").count() >= n || q.contains(&format!(".nth({n})"))
    }

    fn tick(&self) -> bool {
        let f = self.fuel.get();
        if f == 0 {
            return false;
        }
        self.fuel.set(f - 1);
        true
    }

    /// Names for Quint lambda parameters; `_` keeps them apart from the
    /// generator's own `val` names.
    fn fresh(&self, base: &str) -> String {
        let n = self.fresh.get() + 1;
        self.fresh.set(n);
        format!("{base}_{n}")
    }

    /// A Quint constructor application for a variant or enum value.
    fn ctor_q(&self, key: &Option<Key>, con: &str, arg: Option<String>) -> Result<String, String> {
        let key = key.as_ref().ok_or("variant of an unknown type")?;
        let i = self.named(key)?;
        let ty = self.types.borrow();
        if arg.is_some() && ty.decl(i).ctors.iter().any(|(c, t)| c == con && has_abstract(t)) {
            return Err(format!("recursive data type {}", key.2));
        }
        let unit = ty
            .decl(i)
            .ctors
            .iter()
            .any(|(c, t)| c == con && *t == QTy::Unit);
        let c = ty.ctor(i, con);
        Ok(match arg {
            Some(a) if !unit => format!("{c}({a})"),
            _ => c,
        })
    }

    /// A value as a Quint expression, with no path conditions: `Ok(None)`
    /// means the value is an exception.
    fn qv(&self, v: V<'a>) -> Result<Option<String>, String> {
        match self.qv_raw(v)? {
            Some(q) if q.len() > MAX_EXPR => Err("expression too large".into()),
            r => Ok(r),
        }
    }

    fn qv_raw(&self, v: V<'a>) -> Result<Option<String>, String> {
        if !self.tick() {
            return Err("evaluation budget exhausted".into());
        }
        Ok(Some(match v {
            V::Fail(_) => return Ok(None),
            V::Opaque(r) => return Err(r),
            V::Q(s) => s,
            V::Int(n) | V::Num(n, _) => n.to_string(),
            V::Text(s) => quote(&s),
            V::Bool(b) => b.to_string(),
            V::Unit => "()".into(),
            V::Ite(c, a, b) => {
                let (Some(x), Some(y)) = (self.qv(self.force(&a))?, self.qv(self.force(&b))?)
                else {
                    return Err("a conditional exception inside an expression".into());
                };
                format!("(if ({c}) {x} else {y})")
            }
            V::Rec(fs) => {
                let mut parts = Vec::new();
                for (n, t) in fs.iter() {
                    let Some(q) = self.qv(self.force(t))? else {
                        return Ok(None);
                    };
                    parts.push(format!("{}: {q}", fname(n)));
                }
                format!("{{ {} }}", parts.join(", "))
            }
            V::Variant(k, c, t) => {
                let Some(a) = self.qv(self.force(&t))? else {
                    return Ok(None);
                };
                self.ctor_q(&k, &c, Some(a))?
            }
            V::Enum(k, c) => self.ctor_q(&k, &c, None)?,
            V::None_ => "Set()".into(),
            V::Some_(t) => {
                let Some(a) = self.qv(self.force(&t))? else {
                    return Ok(None);
                };
                format!("Set({a})")
            }
            V::Nil | V::Cons(..) => {
                let mut items = Vec::new();
                let mut cur = v;
                let tail = loop {
                    match cur {
                        V::Nil => break None,
                        V::Cons(h, t) => {
                            let Some(q) = self.qv(self.force(&h))? else {
                                return Ok(None);
                            };
                            items.push(q);
                            if items.len() > 100 {
                                return Err("list literal longer than 100".into());
                            }
                            cur = self.force(&t);
                        }
                        other => match self.qv(other)? {
                            Some(q) => break Some(q),
                            None => return Ok(None),
                        },
                    }
                };
                let lit = format!("[{}]", items.join(", "));
                match tail {
                    None => lit,
                    Some(t) if items.is_empty() => t,
                    Some(t) => format!("{lit}.concat({t})"),
                }
            }
            V::Clo(_) | V::Prim(..) | V::OrdPrim(..) | V::Sorting(..) | V::Native(..) | V::TyClo(_) => {
                return Err("a function value in the state".into());
            }
            V::Ty(_) => return Err("a type in the state".into()),
            V::Iface(..) => return Err("an interface value in the state".into()),
            V::Upd(..) | V::Loop(_) | V::LoopRest(_) => return Err("an update value in the state".into()),
        }))
    }

    /// `qv` for operands of builtins: exceptions are not expected here.
    fn qx(&self, v: V<'a>) -> Result<String, String> {
        match self.qv(v)? {
            Some(q) => Ok(q),
            None => Err("an exception inside an expression".into()),
        }
    }

    /// Issue #100: whether every branch of `v`, up to `depth` levels of
    /// `if`, is a known number.
    fn known_number(&self, v: &V<'a>, depth: usize) -> bool {
        match v {
            V::Int(_) | V::Num(..) => true,
            V::Ite(_, x, y) if depth > 0 => {
                self.known_number(&self.force(x), depth - 1) && self.known_number(&self.force(y), depth - 1)
            }
            _ => false,
        }
    }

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
        let cached = self.globals.borrow().get(&key).cloned();
        let th = {
            match cached {
                Some(t) => t,
                None => match self.w.value(p, v) {
                    Some((vp, def)) => match def.expr.as_ref() {
                        Some(e) if is_sorting(&key) => {
                            let n = def
                                .name_with_type
                                .as_ref()
                                .and_then(|n| n.r#type.as_ref())
                                .map_or(0, |t| arity_of(vp, t));
                            // Evaluated with `globals` not borrowed: the
                            // definition may refer to other globals.
                            let f = self.eval(vp, &None, e);
                            let t = if n == 0 {
                                Th::done(f)
                            } else {
                                Th::done(V::Sorting(Rc::new(f), n, Rc::new(vec![]), key.2.as_str().into()))
                            };
                            self.globals.borrow_mut().insert(key.clone(), t.clone());
                            t
                        }
                        Some(e) if native_name(&key).is_some() && native_arity(vp, def) == 2 => {
                            let n = 2;
                            let f = self.eval(vp, &None, e);
                            let name = native_name(&key).unwrap_or_default();
                            let t = Th::done(V::Native(Rc::new(f), n, Rc::new(vec![]), name));
                            self.globals.borrow_mut().insert(key.clone(), t.clone());
                            t
                        }
                        Some(e) => {
                            let t = Th::todo(vp, &None, e);
                            self.globals.borrow_mut().insert(key.clone(), t.clone());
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
                Ok(bf) if arity(bf) == Some(0) => self.builtin(bf, &[]),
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
                        match parse_numeric(s) {
                            Some((m, scale)) => V::Num(m, scale),
                            None => V::Opaque(format!(
                                "numeric literal {s} (more than {NUM_SCALE} decimals)"
                            )),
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
            S::VariantCon(v) => V::Variant(
                v.tycon
                    .as_ref()
                    .map(|c| p.tycon(c.tycon.as_ref()).absolute(&p.id)),
                p.id(v.variant_con_interned_str),
                th(&v.variant_arg),
            ),
            S::EnumCon(x) => V::Enum(
                x.tycon.as_ref().map(|c| p.tycon(Some(c)).absolute(&p.id)),
                p.id(x.enum_con_interned_str),
            ),
            S::App(a) => {
                let mut done = None;
                if self.defs {
                    match self.pure_def(p, env, a) {
                        Ok(r) => return r,
                        Err(xs) => done = xs,
                    }
                }
                let f = ev(&a.fun);
                let args = done.unwrap_or_else(|| a.args.iter().map(|x| Th::todo(p, env, x)).collect());
                self.apply(f, args)
            }
            S::TyApp(a) => {
                // Quint only orders ints, so an ordering builtin at another
                // type must not reach the generated module.
                let ord = a
                    .expr
                    .as_deref()
                    .map(|x| p.expr(x))
                    .and_then(|x| match &x.sum {
                        Some(S::Builtin(b)) => match BF::try_from(*b) {
                            Ok(bf @ (BF::Less | BF::LessEq | BF::Greater | BF::GreaterEq)) => {
                                Some(bf)
                            }
                            _ => None,
                        },
                        _ => None,
                    });
                // Equality, and a map's key lookup, at a type that holds a
                // recursive type's placeholder: two values Daml tells apart
                // can be the same Quint value, so the builtin is refused
                // (issue #113). The first type argument is the compared
                // element (EQUAL, EQUAL_LIST) or the key (GENMAP_*).
                let eq = a.expr.as_deref().map(|x| p.expr(x)).is_some_and(|x| {
                    matches!(&x.sum, Some(S::Builtin(b)) if matches!(BF::try_from(*b), Ok(BF::Equal | BF::EqualList | BF::GenmapInsert | BF::GenmapLookup | BF::GenmapDelete)))
                });
                if eq {
                    if let Some(t) = a.types.first() {
                        if let Ok(qt) = self.qty(p, t, &self.ty_sub(env), 0) {
                            if let Some(n) = self.types.borrow().placeholder(&qt) {
                                return V::Opaque(format!("equality on values of the recursive data type {n}"));
                            }
                        }
                    }
                }
                // GENMAP_KEYS and GENMAP_VALUES list the keys in Daml's
                // order on the key type, so they take it as an argument.
                let keys = a.expr.as_deref().map(|x| p.expr(x)).is_some_and(|x| {
                    matches!(&x.sum, Some(S::Builtin(b)) if matches!(BF::try_from(*b), Ok(BF::GenmapKeys | BF::GenmapValues)))
                });
                // The comparison's type decides how it is written, not
                // the operands' Quint text (issue #95).
                let order = ord.map(|_| match a.types.first() {
                    Some(t) => order(p, t),
                    None => Order::Other,
                });
                match (ord, order) {
                    (Some(bf), Some(o)) if o != Order::Int => V::OrdPrim(bf, Rc::new(vec![]), o == Order::Text),
                    _ if keys => match (ev(&a.expr), a.types.first()) {
                        (V::Prim(bf, have), Some(t)) if have.is_empty() => {
                            let kt = self.qty(p, t, &self.ty_sub(env), 0);
                            V::Prim(bf, Rc::new(vec![Th::done(V::Ty(Rc::new(kt)))]))
                        }
                        (f, _) => f,
                    },
                    _ => self.ty_apply_v(p, env, ev(&a.expr), &a.types),
                }
            }
            S::TyAbs(a) => match a.body.as_deref() {
                Some(body) if self.needs_types(p, e) => V::TyClo(Rc::new(TyClo {
                    p,
                    env: env.clone(),
                    params: a.param.iter().map(|x| p.id(x.var_interned_str)).collect(),
                    body,
                })),
                // Inside a `TyClo`, the parameters shadow its bindings of
                // the same names, as unknown types.
                Some(body) if self.binds_types(env) => {
                    let mut inner = env.clone();
                    for x in &a.param {
                        let why = Err("a type variable the evaluator did not see bound".to_string());
                        inner = extend(&inner, tyname(&p.id(x.var_interned_str)), Th::done(V::Ty(Rc::new(why))));
                    }
                    self.eval(p, &inner, body)
                }
                _ => ev(&a.body),
            },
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
            S::ToInterface(x) => {
                let k = p.tycon(x.template_type.as_ref()).absolute(&p.id);
                V::Iface(k, th(&x.template_expr))
            }
            S::ToRequiredInterface(x) => ev(&x.expr),
            S::FromRequiredInterface(x) => {
                let want = p.tycon(x.requiring_interface.as_ref()).absolute(&p.id);
                self.lift(ev(&x.expr), &|v| match v {
                    V::Iface(k, t) if self.implements(&k, &want) => {
                        V::Some_(Th::done(V::Iface(k, t)))
                    }
                    V::Iface(..) => V::None_,
                    _ => V::Opaque("interface conversion of a symbolic value".into()),
                })
            }
            S::UnsafeFromRequiredInterface(x) => {
                let want = p.tycon(x.requiring_interface.as_ref()).absolute(&p.id);
                self.lift(ev(&x.interface_expr), &|v| match v {
                    V::Iface(k, t) if self.implements(&k, &want) => V::Iface(k, t),
                    V::Iface(..) => V::Fail("wrong interface".into()),
                    _ => V::Opaque("interface conversion of a symbolic value".into()),
                })
            }
            S::FromInterface(x) => {
                let want = p.tycon(x.template_type.as_ref()).absolute(&p.id);
                self.lift(ev(&x.interface_expr), &|v| match v {
                    V::Iface(k, t) if k == want => V::Some_(t),
                    V::Iface(..) => V::None_,
                    _ => V::Opaque("interface conversion of a symbolic value".into()),
                })
            }
            S::UnsafeFromInterface(x) => {
                let want = p.tycon(x.template_type.as_ref()).absolute(&p.id);
                self.lift(ev(&x.interface_expr), &|v| match v {
                    V::Iface(k, t) if k == want => self.force(&t),
                    V::Iface(..) => V::Fail("wrong template".into()),
                    _ => V::Opaque("interface conversion of a symbolic value".into()),
                })
            }
            S::CallInterface(x) => {
                let i = p.tycon(x.interface_type.as_ref()).absolute(&p.id);
                let m = p.id(x.method_interned_name);
                self.lift(ev(&x.interface_expr), &|v| self.instance(v, &i, Some(&m)))
            }
            S::ViewInterface(x) => {
                let i = p.tycon(x.interface.as_ref()).absolute(&p.id);
                self.lift(ev(&x.expr), &|v| self.instance(v, &i, None))
            }
            S::SignatoryInterface(x) => self.lift(ev(&x.expr), &|v| self.template_part(v, true)),
            S::ObserverInterface(x) => self.lift(ev(&x.expr), &|v| self.template_part(v, false)),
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
        if !self.tick() {
            return V::Opaque("evaluation budget exhausted".into());
        }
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
            V::Q(s) => {
                let q = format!("{s}.{}", fname(field));
                if self.known_nil.borrow().contains(&q) {
                    V::Nil
                } else {
                    V::Q(q)
                }
            }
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
            V::Q(s) => self.lift(self.force(&val), &|v| match self.qv(v) {
                Ok(Some(q)) => V::Q(format!("{{ ...{s}, {}: {q} }}", fname(field))),
                Ok(None) => V::Fail("exception".into()),
                Err(e) => V::Opaque(e),
            }),
            _ => V::Opaque("record update of a non-record".into()),
        })
    }

    /// Issue #104: a call of a function of any package but the SDK's
    /// (daml-prim, daml-stdlib, ghc-stdlib, whose functions have summaries
    /// or run as before) as a call of a Quint `pure def`, written once for each function,
    /// instantiation, arity and evaluator mode. The def's body is the
    /// function's result on symbolic parameters, so it is used only where
    /// that result is exact: the body evaluates to a Quint expression
    /// without changing anything the current action records (an unknown
    /// value, a bound list, a sort, an exploded text, the ledger time).
    /// Every argument must be data Quint can write. `Err` means the call is
    /// evaluated as before, with the arguments evaluated so far, if any.
    #[allow(clippy::type_complexity)]
    fn pure_def(&self, p: P<'a>, env: &Env<'a>, a: &'a lf::expr::App) -> Result<V<'a>, Option<Vec<Th<'a>>>> {
        use lf::expr::Sum as S;
        let fun = a.fun.as_deref().ok_or(None)?;
        let mut head = p.expr(fun);
        let mut types: &'a [lf::Type] = &[];
        if let Some(S::TyApp(t)) = &head.sum {
            types = &t.types;
            head = p.expr(t.expr.as_deref().ok_or(None)?);
        }
        let Some(S::Val(v)) = &head.sum else { return Err(None) };
        let key = p.value_ref(v).absolute(&p.id);
        let sdk = self.w.value(p, v).is_none_or(|(vp, _)| crate::audit::is_sdk_package(&vp.name()));
        if (sdk && !self.all_defs) || is_sorting(&key) || native_name(&key).is_some() {
            return Err(None);
        }
        // Class methods (`$c…`: `$cshow`, `$c==`, and what damlc writes for
        // a template, `$csignatory`, `$cobserver`, `$censure`, `$carchive`,
        // with their specialisations) stay inlined.
        if key.2.contains("$c") && !self.all_defs {
            return Err(None);
        }
        // What the body's value depends on besides the function: the
        // types it is applied to, as bound here, and the evaluator's modes.
        // The types as written, with what the type variables in scope are
        // bound to (`qty` would declare the types it meets in the module).
        let tys = if types.is_empty() {
            String::new()
        } else {
            let sub: BTreeMap<String, QTy> = self.ty_sub(env).into_iter().collect();
            // Interned names are the calling package's own.
            format!("{}{types:?}{sub:?}", p.id)
        };
        let mk = format!(
            "{:?}|{}|{}|{}|{}|{}",
            key,
            tys,
            a.args.len(),
            self.no_sort.get(),
            self.in_cmp.get() > 0,
            self.unknown_folds.borrow().is_empty()
        );
        if self.pd_busy.borrow().contains(&mk) || matches!(self.pd_memo.borrow().get(&mk), Some(None)) {
            return Err(None);
        }
        let mut done = Vec::new();
        let mut qs = Vec::new();
        for x in &a.args {
            let v = self.eval(p, env, x);
            let q = match self.qv(v.clone()) {
                Ok(Some(q)) if q.len() <= MAX_DEF_ARG => Some(q),
                _ => None,
            };
            done.push(Th::done(v));
            match q {
                Some(q) => qs.push(q),
                None => {
                    let rest = a.args[done.len()..].iter().map(|x| Th::todo(p, env, x));
                    return Err(Some(done.into_iter().chain(rest).collect()));
                }
            }
        }
        let cached = self.pd_memo.borrow().get(&mk).cloned().flatten();
        let name = match cached {
            Some(n) => n,
            None => {
                self.pd_next.set(self.pd_next.get() + 1);
                let n = format!(
                    "pd{}_{}",
                    self.pd_next.get(),
                    key.2.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>()
                );
                let mark = (
                    self.uses_now.get(),
                    self.any_bools.borrow().len(),
                    self.approx.borrow().len(),
                    self.bounded.get(),
                    self.sorted.get(),
                    self.exploded.get(),
                );
                let fresh = self.fresh.get();
                // The body starts from nothing recorded, so that it shows
                // what it records itself.
                self.uses_now.set(false);
                self.bounded.set(false);
                self.sorted.set(false);
                self.exploded.set(false);
                let params: Vec<String> = (0..a.args.len()).map(|i| format!("{n}_p{i}")).collect();
                // The body gets a budget of its own, out of the action's:
                // a function cheap on known values can be costly on
                // symbolic ones, and is then inlined.
                let fuel = self.fuel.get();
                let cap = fuel.min(DEF_FUEL);
                self.fuel.set(cap);
                self.pd_busy.borrow_mut().insert(mk.clone());
                let f = self.eval(p, env, fun);
                let r = self.apply(f, params.iter().map(|x| Th::done(V::Q(x.clone()))).collect());
                let body = self.qv(r);
                self.pd_busy.borrow_mut().remove(&mk);
                let spent = self.fuel.get() == 0;
                let left = fuel - (cap - self.fuel.get());
                if spent {
                    // A global forced when the budget ran out holds no
                    // value.
                    self.globals.borrow_mut().clear();
                }
                let same = (mark.1, mark.2, false, false, false, false)
                    == (
                        self.any_bools.borrow().len(),
                        self.approx.borrow().len(),
                        self.uses_now.get(),
                        self.bounded.get(),
                        self.sorted.get(),
                        self.exploded.get(),
                    );
                // Back to what the action recorded before; on a failure the
                // inlined call records what it records.
                self.uses_now.set(mark.0);
                self.any_bools.borrow_mut().truncate(mark.1);
                self.approx.borrow_mut().truncate(mark.2);
                self.bounded.set(mark.3);
                self.sorted.set(mark.4);
                self.exploded.set(mark.5);
                match body {
                    // A short body stays inlined: a def would only add a
                    // name to read through. A body naming a value declared
                    // in an action (an unknown value of a global forced
                    // before) cannot stand in the module.
                    Ok(Some(b)) if same && (self.all_defs || b.len() > MIN_DEF_BODY) && !b.contains("anyb_") => {
                        self.fuel.set(left);
                        self.pd_text.borrow_mut().push(format!("  pure def {n}({}) = {b}", params.join(", ")));
                        self.pd_memo.borrow_mut().insert(mk, Some(n.clone()));
                        n
                    }
                    // A failed attempt is given back to the action, from a
                    // refund of one `FUEL` per action, so the inlined call
                    // runs with the budget it had. One that ran out of the
                    // action's own budget is not memoised: it may still
                    // succeed in another action.
                    _ => {
                        let back = (fuel - left).min(self.pd_refund.get());
                        self.pd_refund.set(self.pd_refund.get() - back);
                        self.fuel.set(left + back);
                        if !(spent && cap == fuel) {
                            self.pd_memo.borrow_mut().insert(mk, None);
                        }
                        // The body's fresh names are not written (a def
                        // accepted inside it keeps its own).
                        self.fresh.set(fresh);
                        return Err(Some(done));
                    }
                }
            }
        };
        Ok(V::Q(format!("{name}({})", qs.join(", "))))
    }

    fn apply(&self, f: V<'a>, args: Vec<Th<'a>>) -> V<'a> {
        if args.is_empty() {
            return f;
        }
        if !self.tick() {
            return V::Opaque("evaluation budget exhausted".into());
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
            V::Sorting(f, n, have, name) => {
                let mut all = (*have).clone();
                all.extend(args);
                if all.len() < n {
                    return V::Sorting(f, n, Rc::new(all), name);
                }
                let rest = all.split_off(n);
                let list = self.force(&all[n - 1]);
                let known = self.known_length(list.clone(), 100);
                let len = self.list_len(&list);
                // A sort of a list of known length keeps its length,
                // element by element, so a later loop over it stays exact.
                let keep_len = |r: V<'a>| match r {
                    V::Q(q) if name.starts_with("sort") => (0..len).rev().fold(V::Nil, |t, i| {
                        V::Cons(Th::done(V::Q(format!("({q})[{i}]"))), Th::done(t))
                    }),
                    r => r,
                };
                let r = if self.no_sort.get() {
                    if known {
                        self.apply((*f).clone(), all)
                    } else {
                        V::Opaque(SORT_UNKNOWN.into())
                    }
                } else if known && self.concrete(&list, 0) {
                    self.apply((*f).clone(), all)
                } else {
                    self.sorted.set(true);
                    match self.sort_q(&name, &all) {
                        // A comparator the helpers cannot take runs Daml's
                        // definition, as before #70; a limit goes to the retry.
                        V::Opaque(e) if known && !is_limit(&e) => self.apply((*f).clone(), all),
                        q if known => keep_len(q),
                        q => q,
                    }
                };
                self.apply(r, rest)
            }
            V::Native(f, n, have, name) => {
                let mut all = (*have).clone();
                all.extend(args);
                if all.len() < n {
                    return V::Native(f, n, Rc::new(all), name);
                }
                let rest = all.split_off(n);
                let r = match self.native(name, &all) {
                    Some(r) => r,
                    None => self.apply((*f).clone(), all),
                };
                self.apply(r, rest)
            }
            V::OrdPrim(b, have, text) => {
                let mut all = (*have).clone();
                all.extend(args);
                if all.len() < 2 {
                    return V::OrdPrim(b, Rc::new(all), text);
                }
                let rest = all.split_off(2);
                let r = match self.builtin(b, &all) {
                    v @ (V::Bool(_) | V::Fail(_)) => v,
                    // Parties and text compare by their rank in Daml's
                    // order: inside a sort comparator (issue #70), and
                    // since #71 everywhere by default, as `isDigit`
                    // compares the code points of an exploded text. With
                    // --any-value a comparison outside a sort stays an
                    // unknown value, as an exploded text does: the model's
                    // texts are party names, so a rank would decide the
                    // branch the way they happen to sort.
                    _ if text && (self.in_cmp.get() > 0 || !self.any_value) => self.rank_cmp(b, &all),
                    v @ V::Opaque(_) => v,
                    _ => V::Opaque(format!(
                        "{} on text, parties or structured values",
                        b.as_str_name()
                    )),
                };
                self.apply(r, rest)
            }
            V::Ite(c, a, b) => V::Ite(
                c,
                Th::done(self.apply(self.force(&a), args.clone())),
                Th::done(self.apply(self.force(&b), args)),
            ),
            V::Loop(lp) => {
                if lp.bounded {
                    self.bounded.set(true);
                }
                self.apply(self.force(&lp.unrolled), args)
            }
            V::Fail(_) | V::Opaque(_) => f,
            // Issue #81: two Daml-LF updates are functions, `FetchByKey` of
            // the key and `QueryNByKey` (what `lookupNByKey` compiles to) of
            // the number of contracts and the key (`typeOfUpdate` in Canton's
            // validation/Typing.scala). Keys are not modelled. Any other
            // update applied to an argument is an evaluator bug, below.
            V::Upd(_, _, u)
                if matches!(
                    u.sum,
                    Some(lf::update::Sum::FetchByKey(_) | lf::update::Sum::QueryNByKey(_))
                ) =>
            {
                V::Opaque("contract key updates".into())
            }
            _ => V::Opaque("application of a non-function".into()),
        }
    }

    /// A `V::Native` function applied to all its arguments, as one Quint
    /// expression, or `None` to run its Daml definition.
    /// - `zip (keys m) (values m)` (how daml-stdlib's `DA.Map.toList` lists
    ///   a map's entries, issue #78): `daMapPairs`, the `(key, value)` tuples
    ///   in Daml's key order. The two lists have the same length. Any other
    ///   pair of lists runs Daml's `zip`.
    /// - `splitOn sep t` (issue #117), by default, with a known non-empty
    ///   `sep` and a `t` the model does not know (a Quint expression; a known
    ///   text runs the definition): `strSplit(sep, t)`, a lookup in the
    ///   module's `STR_SPLIT` table (`str_tables`). `t` is one of the model's
    ///   strings, as for EXPLODE_TEXT (#71), and the table lists Daml's
    ///   pieces for each that holds `sep`. Daml's definition
    ///   (digital-asset/daml, sdk/compiler/damlc/daml-stdlib-src/DA/Text.daml,
    ///   `splitOn` and `splitOnHelper`, with `stripInfix` from DA/List.daml,
    ///   read 2026-12-20) cuts at the leftmost match, again and again, and
    ///   keeps empty pieces, as Rust's `str::split` does; `splitOn "" t` is
    ///   `[t]`, so an empty `sep` runs the definition. The lookup is exact
    ///   on the model's strings, so unlike an `STR_CHARS` lookup it does not
    ///   mark the action (`exploded`): a `pure def` may hold it, and an
    ///   action that meets a limit is not retried without it; a retry
    ///   without the sort helpers keeps it (by construction: no fixture
    ///   reaches that retry with a split, so no test pins it). With --any-value the definition
    ///   runs as before (an exploded unknown text stays unknown there, #71).
    fn native(&self, name: &str, args: &[Th<'a>]) -> Option<V<'a>> {
        match name {
            "zip" if args.len() == 2 => {
                let (V::Q(a), V::Q(b)) = (self.force(&args[0]), self.force(&args[1])) else {
                    return None;
                };
                map_pairs(&a, &b).map(V::Q)
            }
            "splitOn" if args.len() == 2 && !self.any_value => {
                let V::Text(sep) = self.force(&args[0]) else {
                    return None;
                };
                if sep.is_empty() {
                    return None;
                }
                let V::Q(t) = self.force(&args[1]) else {
                    return None;
                };
                Some(V::Q(format!("strSplit({}, {t})", quote(&sep))))
            }
            _ => None,
        }
    }

    fn builtin(&self, b: BF, args: &[Th<'a>]) -> V<'a> {
        match self.builtin_raw(b, args) {
            V::Q(q) if q.len() > MAX_EXPR => V::Opaque("expression too large".into()),
            v => v,
        }
    }

    fn builtin_raw(&self, b: BF, args: &[Th<'a>]) -> V<'a> {
        if !self.tick() {
            return V::Opaque("evaluation budget exhausted".into());
        }
        match b {
            BF::Error | BF::FailWithStatus => return V::Fail("error".into()),
            BF::Trace => return self.force(&args[1]),
            _ => {}
        }
        let vs: Vec<V<'a>> = args.iter().map(|a| self.force(a)).collect();
        // A fold over a list of unknown length goes to `fold` (issue #54),
        // unless its function or its initial value is unknown or fails too.
        if matches!(b, BF::Foldl | BF::Foldr)
            && matches!(&vs[2], V::Opaque(r) if !is_limit(r))
            && !matches!(vs[0], V::Fail(_) | V::Opaque(_))
            && !matches!(vs[1], V::Fail(_) | V::Opaque(_))
        {
            return self.fold(b == BF::Foldl, &vs[0], args[1].clone(), vs[2].clone());
        }
        if let Some(v) = vs.iter().find(|v| matches!(v, V::Fail(_) | V::Opaque(_))) {
            return v.clone();
        }
        // Issue #100: a joined operand of `+`, `-` or an Int64 `*` is
        // written as one Quint `if`, instead of applying the builtin once
        // per branch below: a chain of such operations over joined amounts
        // grew exponentially. MUL_NUMERIC, divisions and comparisons keep
        // the per-branch lifting, as #100 scoped it (one `if` would mean the
        // same there; a comparison at a record or text type is decided by
        // its type before it gets here, #95). An operand `qv` cannot write
        // (a failing branch, say) is lifted as before. An operand whose
        // branches, up to 8 levels of `if`, are all known numbers is still
        // lifted, so each branch keeps a known result (a later `show` or
        // comparison can then be decided).
        let mut vs = vs;
        if matches!(b, BF::AddInt64 | BF::AddNumeric | BF::SubInt64 | BF::SubNumeric | BF::MulInt64) {
            for v in vs.iter_mut() {
                if matches!(v, V::Ite(..)) && !self.known_number(v, 8) {
                    if let Ok(Some(q)) = self.qv(v.clone()) {
                        *v = V::Q(q);
                    }
                }
            }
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
        // The result scale of MUL/DIV/CAST_NUMERIC comes from their first
        // argument, a Numeric literal of that scale (`numericOne`).
        let wscale = match vs.first() {
            Some(V::Num(_, k)) => Some(*k),
            _ => None,
        };
        // From here on a Numeric literal is just its fixed-point int.
        let vs: Vec<V<'a>> = vs
            .into_iter()
            .map(|v| match v {
                V::Num(m, _) => V::Int(m),
                v => v,
            })
            .collect();
        let q = |i: usize| self.qx(vs[i].clone());
        let bin2 = |x: usize, y: usize, op: &str| match (q(x), q(y)) {
            (Ok(x), Ok(y)) => V::Q(format!("({x} {op} {y})")),
            (Err(e), _) | (_, Err(e)) => V::Opaque(e),
        };
        let bin = |op: &str| bin2(0, 1, op);
        // Integer division: Daml raises on a zero divisor.
        // Integer division and remainder truncate towards zero in Daml.
        // `truncDiv` / `truncMod` say so explicitly, so the model does not
        // depend on how the backend's `/` and `%` treat negatives.
        let div = |x: usize, y: usize, op: &str| {
            let f = if op == "/" { "truncDiv" } else { "truncMod" };
            let call = || match (q(x), q(y)) {
                (Ok(a), Ok(b)) => V::Q(format!("{f}({a}, {b})")),
                (Err(e), _) | (_, Err(e)) => V::Opaque(e),
            };
            match (&vs[x], &vs[y]) {
                (_, Int(0)) => V::Fail("division by zero".into()),
                (Int(a), Int(b)) => Int(if op == "/" { a / b } else { a % b }),
                (_, Int(_)) => call(),
                _ => match q(y) {
                    Ok(d) => V::Ite(
                        format!("({d} == 0)"),
                        Th::done(V::Fail("division by zero".into())),
                        Th::done(call()),
                    ),
                    Err(e) => V::Opaque(e),
                },
            }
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
            BF::DivInt64 => div(0, 1, "/"),
            BF::ModInt64 => div(0, 1, "%"),
            // Fixed-point Numeric arithmetic, rounded half to even like Daml.
            // `x * y` has 2 * NUM_SCALE decimals; keep `s`, then rescale.
            BF::MulNumeric => {
                let Some(sc) = wscale.filter(|k| *k <= NUM_SCALE) else {
                    return V::Opaque("MUL_NUMERIC with an unknown result scale".into());
                };
                let (d, e) = (pow10(2 * NUM_SCALE - sc), pow10(NUM_SCALE - sc));
                match (&vs[1], &vs[2]) {
                    // Too big for i128 (Daml allows 38 digits): Quint ints
                    // are unbounded, so leave it to Quint.
                    (Int(x), Int(y)) if num_mul(*x, *y, sc).is_some() => {
                        Int(num_mul(*x, *y, sc).unwrap_or_default())
                    }
                    _ => match (q(1), q(2)) {
                        (Ok(x), Ok(y)) => {
                            V::Q(rescale(format!("roundHalfEven({x} * {y}, {d})"), e))
                        }
                        (Err(err), _) | (_, Err(err)) => V::Opaque(err),
                    },
                }
            }
            // `x / y` with `s` decimals is `x * 10^s / y`, rounded.
            BF::DivNumeric => {
                let Some(sc) = wscale.filter(|k| *k <= NUM_SCALE) else {
                    return V::Opaque("DIV_NUMERIC with an unknown result scale".into());
                };
                let (m, e) = (pow10(sc), pow10(NUM_SCALE - sc));
                match (&vs[1], &vs[2]) {
                    (_, Int(0)) => V::Fail("division by zero".into()),
                    (Int(x), Int(y)) if num_div(*x, *y, sc).is_some() => {
                        Int(num_div(*x, *y, sc).unwrap_or_default())
                    }
                    _ => match (q(1), q(2)) {
                        (Ok(x), Ok(y)) => {
                            let r = V::Q(rescale(format!("roundHalfEven({x} * {m}, {y})"), e));
                            if matches!(vs[2], Int(_)) {
                                r
                            } else {
                                V::Ite(
                                    format!("({y} == 0)"),
                                    Th::done(V::Fail("division by zero".into())),
                                    Th::done(r),
                                )
                            }
                        }
                        (Err(err), _) | (_, Err(err)) => V::Opaque(err),
                    },
                }
            }
            // A cast to fewer decimals fails if it would lose precision.
            BF::CastNumeric => {
                let Some(sc) = wscale else {
                    return V::Opaque("CAST_NUMERIC with an unknown result scale".into());
                };
                if sc >= NUM_SCALE {
                    return vs[1].clone();
                }
                let e = pow10(NUM_SCALE - sc);
                match &vs[1] {
                    Int(x) => match num_cast(*x, sc) {
                        Some(x) => Int(x),
                        None => V::Fail("CAST_NUMERIC loses precision".into()),
                    },
                    _ => match q(1) {
                        Ok(x) => V::Ite(
                            format!("({x} % {e} == 0)"),
                            Th::done(vs[1].clone()),
                            Th::done(V::Fail("CAST_NUMERIC loses precision".into())),
                        ),
                        Err(err) => V::Opaque(err),
                    },
                }
            }
            BF::Int64ToNumeric => match &vs[1] {
                Int(x) => Int(x * pow10(NUM_SCALE)),
                _ => match q(1) {
                    Ok(x) => V::Q(format!("({x} * {})", pow10(NUM_SCALE))),
                    Err(err) => V::Opaque(err),
                },
            },
            // Truncates towards zero (`truncDiv`, whatever Quint's `/` does
            // on negatives in the backend at hand).
            BF::NumericToInt64 => match &vs[0] {
                Int(x) => Int(x / pow10(NUM_SCALE)),
                _ => match q(0) {
                    Ok(x) => V::Q(format!("truncDiv({x}, {})", pow10(NUM_SCALE))),
                    Err(err) => V::Opaque(err),
                },
            },
            // ROUND_NUMERIC n x: x rounded half to even to n decimals. Daml
            // raises when n is outside [scale - 37, scale] of x's type; the
            // model does not know that scale and accepts any n >= scale.
            BF::RoundNumeric => match &vs[0] {
                Int(n) if *n >= NUM_SCALE as i128 => vs[1].clone(),
                Int(n) if *n >= NUM_SCALE as i128 - 37 => {
                    let d = pow10((NUM_SCALE as i128 - n) as u32);
                    match &vs[1] {
                        Int(x) => Int(num_round(*x, *n)),
                        _ => match q(1) {
                            Ok(x) => V::Q(format!("(roundHalfEven({x}, {d}) * {d})")),
                            Err(err) => V::Opaque(err),
                        },
                    }
                }
                _ => V::Opaque("ROUND_NUMERIC to a symbolic or out-of-range scale".into()),
            },
            // INT64_TO_TEXT (`show` on an Int): "the decimal representation
            // of the integer" (digital-asset/canton,
            // community/daml-lf/spec/daml-lf-2.rst, INT64_TO_TEXT, read
            // 2026-12-16), with a leading `-` when negative. Quint has no
            // int-to-string, so the text of an unknown Int is unknown: an
            // unknown value, which --any-value approximates where it is used
            // (a `case` on it takes either way, a value of it any value of
            // its type), never a placeholder text that a comparison could
            // decide.
            BF::Int64ToText => match &vs[0] {
                Int(x) => Text(x.to_string()),
                _ => V::Opaque("text of an unknown Int".into()),
            },
            BF::TimestampToUnixMicroseconds
            | BF::UnixMicrosecondsToTimestamp
            | BF::DateToUnixDays
            | BF::UnixDaysToDate
            | BF::PartyToText
            | BF::CoerceContractId => vs[0].clone(),
            // Daml lists a map's entries in ascending key order, by the
            // builtin order on the key type (issue #74): `DA.Map.keys`,
            // `values` and `toList`, `DA.Set.toList` (a `Set` is a
            // `GenMap k ()`) and `DA.TextMap.toList`. GENMAP_KEYS and
            // GENMAP_VALUES take the key type first (`V::Ty`); a TextMap's
            // keys are Text.
            BF::GenmapKeys | BF::GenmapValues | BF::TextmapToList => {
                let (kt, mi) = match (b, &vs[0]) {
                    (BF::TextmapToList, _) => (Ok(QTy::Str), 0),
                    (_, V::Ty(t)) => ((**t).clone(), 1),
                    _ => (Err("a key type the evaluator did not see".into()), 1),
                };
                let (m, lt) = match (kt, q(mi)) {
                    (_, Err(e)) => return V::Opaque(e),
                    (Err(e), _) => return V::Opaque(format!("the key order of a map: {e}")),
                    (Ok(kt), Ok(m)) => match self.key_lt_def(&kt) {
                        Ok(lt) => (m, lt),
                        Err(e) => return V::Opaque(e),
                    },
                };
                let h = match b {
                    BF::GenmapKeys => "daMapKeys",
                    BF::GenmapValues => "daMapValues",
                    _ => "daMapEntries",
                };
                V::Q(format!("{h}({m}, {lt})"))
            }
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
                    (V::Unit, V::Unit) | (V::Nil, V::Nil) | (V::None_, V::None_) => {
                        Some(std::cmp::Ordering::Equal)
                    }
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
                    // An ordering reaches here as `V::Prim` only at a type
                    // the model holds as ints (see `Order`); at any other
                    // type `V::OrdPrim` keeps only a concrete result.
                    None => bin(op),
                }
            }
            BF::EqualList => match (q(1), q(2)) {
                (Ok(x), Ok(y)) => V::Q(format!("({x} == {y})")),
                (Err(e), _) | (_, Err(e)) => V::Opaque(e),
            },
            // EXPLODE_TEXT: the text's code points, each a text of its own
            // (issue #71). By default a symbolic text is one of the model's
            // strings, so its list is looked up in `STR_CHARS` (see
            // `str_tables`). With --any-value it stays an unknown value, as
            // before #71: the model's texts are party names, on which a
            // check such as `length t <= 280` always passes, and the
            // approximation keeps its failing branch.
            BF::ExplodeText => match &vs[0] {
                Text(t) => t.chars().rev().fold(V::Nil, |l, c| {
                    V::Cons(Th::done(Text(c.to_string())), Th::done(l))
                }),
                _ if self.no_sort.get() || self.any_value => V::Opaque(EXPLODE_UNKNOWN.into()),
                _ => match q(0) {
                    Ok(x) => {
                        self.exploded.set(true);
                        V::Q(format!("STR_CHARS.get({x})"))
                    }
                    Err(e) => V::Opaque(e),
                },
            },
            // IMPLODE_TEXT: the texts of a known list, concatenated. A
            // symbolic element is a concatenation Quint cannot write, as
            // for APPEND_TEXT; so is a list of unknown length, and a joined
            // element (`if`), which APPEND_TEXT would lift per branch. The
            // elements are read in order: a failing element after a
            // symbolic one gives the concatenation reason, not the failure
            // Daml (which evaluates every element first) would give; with
            // --any-value that keeps a path Daml would abort, which
            // over-approximates.
            BF::ImplodeText => {
                let mut out = String::new();
                let mut l = vs[0].clone();
                loop {
                    match l {
                        V::Nil => break Text(out),
                        V::Cons(h, t) => match self.force(&h) {
                            Text(x) => {
                                out.push_str(&x);
                                l = self.force(&t);
                            }
                            V::Fail(e) => break V::Fail(e),
                            V::Opaque(e) => break V::Opaque(e),
                            _ => break V::Opaque("text concatenation of symbolic text".into()),
                        },
                        V::Fail(e) => break V::Fail(e),
                        V::Opaque(e) => break V::Opaque(e),
                        _ => break V::Opaque("text concatenation of symbolic text".into()),
                    }
                }
            }
            BF::AppendText => match (&vs[0], &vs[1]) {
                (Text(x), Text(y)) => Text(format!("{x}{y}")),
                _ => V::Opaque("text concatenation of symbolic text".into()),
            },
            // Parties are modelled as their text: partyFromText always succeeds.
            BF::TextToParty => V::Some_(Th::done(vs[0].clone())),
            BF::Foldl | BF::Foldr => {
                self.fold(b == BF::Foldl, &vs[0], args[1].clone(), vs[2].clone())
            }
            BF::GenmapEmpty | BF::TextmapEmpty => V::Q("Map()".into()),
            BF::GenmapInsert | BF::TextmapInsert => match (q(0), q(1), q(2)) {
                (Ok(k), Ok(v), Ok(m)) => V::Q(format!("{m}.put({k}, {v})")),
                (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => V::Opaque(e),
            },
            BF::GenmapLookup | BF::TextmapLookup => match (q(0), q(1)) {
                (Ok(k), Ok(m)) => V::Q(format!(
                    "(if ({m}.keys().contains({k})) Set({m}.get({k})) else Set())"
                )),
                (Err(e), _) | (_, Err(e)) => V::Opaque(e),
            },
            BF::GenmapDelete | BF::TextmapDelete => match (q(0), q(1)) {
                (Ok(k), Ok(m)) => {
                    let x = self.fresh("k");
                    V::Q(format!(
                        "{m}.keys().exclude(Set({k})).mapBy({x} => {m}.get({x}))"
                    ))
                }
                (Err(e), _) | (_, Err(e)) => V::Opaque(e),
            },
            BF::GenmapSize | BF::TextmapSize => match q(0) {
                Ok(m) => V::Q(format!("{m}.keys().size()")),
                Err(e) => V::Opaque(e),
            },
            _ => V::Opaque(format!("builtin {}", b.as_str_name())),
        }
    }

    /// `foldl f z xs` / `foldr f z xs`. A concrete list prefix is unrolled;
    /// a symbolic list becomes a Quint `foldl` whose step function is `f`
    /// evaluated on symbolic arguments.
    fn fold(&self, left: bool, f: &V<'a>, z: Th<'a>, list: V<'a>) -> V<'a> {
        let mut items = Vec::new();
        let mut cur = list;
        let tail = loop {
            match cur {
                V::Nil => break None,
                V::Cons(h, t) => {
                    items.push(h);
                    cur = self.force(&t);
                }
                V::Q(s) => break Some(s),
                V::Opaque(r) if !is_limit(&r) => return self.fold_unknown(left, f, z, items, r),
                V::Fail(_) | V::Opaque(_) => return cur,
                V::Ite(c, a, b) => {
                    // fold f z (prefix ++ (if c then a else b))
                    let branch = |t: &Th<'a>| {
                        let mut l = Th::done(self.force(t));
                        for h in items.iter().rev() {
                            l = Th::done(V::Cons(h.clone(), l));
                        }
                        Th::done(self.fold(left, f, z.clone(), self.force(&l)))
                    };
                    return V::Ite(c.clone(), branch(&a), branch(&b));
                }
                _ => return V::Opaque("fold over a non-list".into()),
            }
        };
        let step = |acc: Th<'a>, x: Th<'a>| -> Th<'a> {
            let args = if left { vec![acc, x] } else { vec![x, acc] };
            Th::done(self.apply(f.clone(), args))
        };
        let sym = |acc: Th<'a>, l: &str| -> V<'a> {
            let (a, i) = (self.fresh("acc"), self.fresh("i"));
            let accq = match self.qv(self.force(&acc)) {
                Ok(Some(q)) => q,
                Ok(None) => return V::Fail("exception".into()),
                Err(e) => return V::Opaque(e),
            };
            // foldl visits elements in order; foldr walks the indices backwards.
            let (x, over) = if left {
                (i.clone(), l.to_string())
            } else {
                (
                    format!("{l}.nth({l}.length() - 1 - {i})"),
                    format!("range(0, {l}.length())"),
                )
            };
            let body = self.force(&step(Th::done(V::Q(a.clone())), Th::done(V::Q(x))));
            let body = match self.qv(body) {
                Ok(Some(q)) => q,
                Ok(None) => return V::Opaque("a fold step that can fail".into()),
                Err(e) => return V::Opaque(e),
            };
            V::Q(format!("{over}.foldl({accq}, ({a}, {i}) => {body})"))
        };
        // A symbolic tail whose step is not a pure Quint expression (an
        // update, say): unroll it for each length up to `lists.symbolic`.
        if let Some(l) = &tail {
            let probe = sym(z.clone(), l);
            // With a bound of 0 every list is already that deep, but the
            // empty case must still be unrolled.
            if matches!(probe, V::Opaque(_)) && (self.lists.symbolic == 0 || !self.depth_bounded(l)) {
                let was_bounded = self.bounded.get();
                let max = self.lists.symbolic;
                let mut acc = V::Fail(BOUND_CUT.into());
                for n in (0..=max).rev() {
                    let mut lst = Th::done(V::Nil);
                    for i in (0..n).rev() {
                        lst = Th::done(V::Cons(Th::done(V::Q(format!("{l}.nth({i})"))), lst));
                    }
                    for h in items.iter().rev() {
                        lst = Th::done(V::Cons(h.clone(), lst));
                    }
                    let r = self.fold(left, f, z.clone(), self.force(&lst));
                    acc = if n == max {
                        self.bounded.set(true);
                        V::Ite(format!("({l}.length() <= {n})"), Th::done(r), Th::done(acc))
                    } else {
                        V::Ite(format!("({l}.length() == {n})"), Th::done(r), Th::done(acc))
                    };
                }
                // Issue #57: a loop over the whole symbolic list may become
                // a Quint fold when `Gen::run` runs it; until then it is not
                // bounded.
                if self.fold_loops && items.is_empty() && self.all_updates(&acc) {
                    let bounded = self.bounded.get();
                    self.bounded.set(was_bounded);
                    return V::Loop(Rc::new(LoopV {
                        left,
                        f: f.clone(),
                        z,
                        list: l.clone(),
                        unrolled: Th::done(acc),
                        bounded,
                    }));
                }
                return acc;
            }
        }
        if left {
            let mut acc = z;
            for x in items {
                acc = step(acc, x);
            }
            match tail {
                None => self.force(&acc),
                Some(l) => sym(acc, &l),
            }
        } else {
            let mut acc = match tail {
                None => z,
                Some(l) => Th::done(sym(z, &l)),
            };
            for x in items.into_iter().rev() {
                acc = step(acc, x);
            }
            self.force(&acc)
        }
    }

    /// A fold over the known elements `items` followed by a tail of unknown
    /// length, unknown for reason `r` (issue #54). The tail is taken as 0 to
    /// `lists.unknown_loops` elements, each unknown for the same reason.
    /// Where none of those folds decides an update, the result is a plain
    /// value and stays unknown, as before. Where one does, the default mode
    /// drops the choice with a reason that names the loop, and --any-value
    /// picks one of the folds with fresh `anyb`s, longest last, and marks
    /// the action as bounded.
    fn fold_unknown(&self, left: bool, f: &V<'a>, z: Th<'a>, items: Vec<Th<'a>>, r: String) -> V<'a> {
        let why = format!("update over a list of unknown length ({r})");
        // A fold nested inside another over a list unknown for the same
        // reason keeps an unknown result, as before #54. That is the walk
        // of a recursive type (`concatMap ids vs` inside `ids`), which
        // would branch at every level if unrolled, but also a second list
        // read out of the same kind of value; an update there drops the
        // action with the bare reason.
        if self.unknown_folds.borrow().contains(&r) {
            return V::Opaque(r);
        }
        if self.any_depth.get() >= MAX_ANY_DEPTH {
            return V::Opaque(why);
        }
        self.any_depth.set(self.any_depth.get() + 1);
        self.unknown_folds.borrow_mut().push(r.clone());
        let results: Vec<V<'a>> = (0..=self.lists.unknown_loops)
            .map(|n| {
                let mut l = Th::done(V::Nil);
                for _ in 0..n {
                    l = Th::done(V::Cons(Th::done(V::Opaque(r.clone())), l));
                }
                for h in items.iter().rev() {
                    l = Th::done(V::Cons(h.clone(), l));
                }
                self.fold(left, f, z.clone(), self.force(&l))
            })
            .collect();
        self.unknown_folds.borrow_mut().pop();
        self.any_depth.set(self.any_depth.get() - 1);
        // A limit inside one of the folds (the budget, say) keeps its own
        // reason in both modes, so it is never approximated or reported as
        // the loop.
        if let Some(V::Opaque(x)) = results.iter().find(|v| matches!(v, V::Opaque(x) if is_limit(x))) {
            return V::Opaque(x.clone());
        }
        if !results.iter().any(|v| self.decides_update(v)) {
            return V::Opaque(r);
        }
        if !self.any_value {
            return V::Opaque(why);
        }
        // Any other unknown result cannot be approximated here.
        if results.iter().any(|v| matches!(v, V::Opaque(_))) {
            return V::Opaque(why);
        }
        {
            let mut a = self.approx.borrow_mut();
            if !a.contains(&r) {
                a.push(r.clone());
            }
        }
        self.bounded.set(true);
        let mut it = results.into_iter().rev();
        let mut v = it.next().unwrap();
        for alt in it {
            let b = self.fresh("anyb");
            self.any_bools.borrow_mut().push(b.clone());
            v = V::Ite(b, Th::done(alt), Th::done(v));
        }
        v
    }

    /// Whether every outcome of `v` is an update (issue #57): an unrolled
    /// loop that builds a function (continuation-passing style) or a value
    /// of another applicative (`mapA` over `Optional`) is not a loop of
    /// updates.
    fn all_updates(&self, v: &V<'a>) -> bool {
        match v {
            V::Upd(..) | V::Loop(_) | V::Fail(_) => true,
            V::Ite(_, a, b) => self.all_updates(&self.force(a)) && self.all_updates(&self.force(b)),
            _ => false,
        }
    }

    /// Whether `v` is, or may be, an update or a function: a fold whose
    /// result is one decides what the transaction does. A function covers
    /// folds in continuation-passing style (a `foldr` that builds the
    /// action to run, as the fixture's `SweepK` does), whose result is
    /// applied later. `foldlA` and `mapA_` give updates directly.
    fn decides_update(&self, v: &V<'a>) -> bool {
        match v {
            V::Upd(..) | V::Clo(_) | V::Prim(..) | V::OrdPrim(..) | V::Native(..) | V::Loop(_) => true,
            V::Ite(_, a, b) => {
                self.decides_update(&self.force(a)) || self.decides_update(&self.force(b))
            }
            _ => false,
        }
    }

    /// --any-value: a `case` on a value that is unknown (or that Quint
    /// cannot inspect) takes any of its alternatives.
    fn any_alt(&self, p: P<'a>, env: &Env<'a>, r: String, alts: &'a [lf::CaseAlt]) -> V<'a> {
        use lf::case_alt::Sum as A;
        let body = |a: &'a lf::CaseAlt, env: &Env<'a>| match a.body.as_ref() {
            Some(b) => self.eval(p, env, b),
            None => V::Opaque("alternative without body".into()),
        };
        if self.any_depth.get() >= MAX_ANY_DEPTH {
            return V::Opaque(ANY_TOO_DEEP.into());
        }
        // Any alternative; what its pattern binds is unknown too.
        let unknown = || Th::done(V::Opaque(r.clone()));
        let bind = |a: &'a lf::CaseAlt| -> Env<'a> {
            match a.sum.as_ref() {
                Some(A::Variant(x)) => extend(env, p.id(x.binder_interned_str), unknown()),
                Some(A::Cons(x)) => {
                    let e = extend(env, p.id(x.var_head_interned_str), unknown());
                    extend(&e, p.id(x.var_tail_interned_str), unknown())
                }
                Some(A::OptionalSome(x)) => extend(env, p.id(x.var_body_interned_str), unknown()),
                _ => env.clone(),
            }
        };
        self.any_depth.set(self.any_depth.get() + 1);
        let results: Vec<V<'a>> = alts.iter().map(|a| body(a, &bind(a))).collect();
        self.any_depth.set(self.any_depth.get() - 1);
        // A plain value stays unknown: it becomes a nondeterministic
        // value where the model uses it. Only a choice between
        // updates needs a nondeterministic branch here.
        if !results.iter().any(|v| matches!(v, V::Upd(..))) {
            return V::Opaque(r);
        }
        {
            let mut a = self.approx.borrow_mut();
            if !a.contains(&r) {
                a.push(r.clone());
            }
        }
        let mut it = results.into_iter().rev();
        let mut v = it.next().unwrap();
        for alt in it {
            let b = self.fresh("anyb");
            self.any_bools.borrow_mut().push(b.clone());
            v = V::Ite(b, Th::done(alt), Th::done(v));
        }
        v
    }

    /// `<`, `<=`, `>`, `>=` on parties or text (inside a sort comparator
    /// since #70, anywhere by default since #71): their ranks in `STR_RANK`, which orders every string of the model as
    /// Daml does (see `str_rank`).
    fn rank_cmp(&self, b: BF, args: &[Th<'a>]) -> V<'a> {
        let op = match b {
            BF::Less => "<",
            BF::LessEq => "<=",
            BF::Greater => ">",
            BF::GreaterEq => ">=",
            _ => return V::Opaque(format!("builtin {}", b.as_str_name())),
        };
        let x = self.qv(self.force(&args[0]));
        let y = self.qv(self.force(&args[1]));
        match (x, y) {
            (Ok(Some(x)), Ok(Some(y))) => V::Q(format!("(STR_RANK.get({x}) {op} STR_RANK.get({y}))")),
            (Err(e), _) | (_, Err(e)) => V::Opaque(e),
            _ => V::Opaque("a comparison of a failing value".into()),
        }
    }

    /// The name of a Quint `pure def` that is Daml's `<` on the key type
    /// `kt`, declared once per type (`key_lts`), so that a call of a map
    /// helper does not repeat the comparison.
    fn key_lt_def(&self, kt: &QTy) -> Result<String, String> {
        let id = format!("{kt:?}");
        if let Some((n, _)) = self.key_lts.borrow().iter().find(|(_, (i, _))| *i == id) {
            return Ok(format!("daKeyLt{n}"));
        }
        let lt = key_lt(&self.types.borrow(), &|b| self.fresh(b), kt, "a", "b", 0)?;
        let mut defs = self.key_lts.borrow_mut();
        let n = defs.len();
        defs.insert(n, (id, lt));
        Ok(format!("daKeyLt{n}"))
    }

    /// Whether `env` binds a type variable (it is inside a `TyClo`).
    fn binds_types(&self, mut env: &Env<'a>) -> bool {
        while let Some(n) = env {
            if n.name.starts_with('\'') {
                return true;
            }
            env = &n.next;
        }
        false
    }

    /// The type variables bound in `env` (see `TyClo`), as `qty` takes them.
    fn ty_sub(&self, mut env: &Env<'a>) -> HashMap<String, QTy> {
        let mut sub = HashMap::new();
        while let Some(n) = env {
            if let Some(v) = n.name.strip_prefix('\'') {
                // The innermost binding wins; one without a model type
                // shadows the outer ones as an unknown variable.
                if let V::Ty(t) = self.force(&n.val) {
                    let q = t.as_ref().clone().unwrap_or_else(|_| QTy::Var(tyvar(v)));
                    sub.entry(v.to_string()).or_insert(q);
                }
            }
            env = &n.next;
        }
        sub
    }

    /// A value applied to type arguments: a `TyClo` binds them, an `if`
    /// between two values applies each, anything else ignores them.
    fn ty_apply_v(&self, p: P<'a>, env: &Env<'a>, f: V<'a>, types: &'a [lf::Type]) -> V<'a> {
        match f {
            V::TyClo(c) => self.ty_apply(p, env, c, types),
            V::Ite(c, x, y) => V::Ite(
                c,
                Th::done(self.ty_apply_v(p, env, self.force(&x), types)),
                Th::done(self.ty_apply_v(p, env, self.force(&y), types)),
            ),
            f => f,
        }
    }

    /// A `TyClo` applied to the type arguments `types`, written in `p` under
    /// `env`.
    fn ty_apply(&self, p: P<'a>, env: &Env<'a>, c: Rc<TyClo<'a>>, types: &'a [lf::Type]) -> V<'a> {
        let sub = self.ty_sub(env);
        let n = c.params.len().min(types.len());
        let mut inner = c.env.clone();
        for (v, t) in c.params.iter().zip(types) {
            let q = self.qty(p, t, &sub, 0);
            inner = extend(&inner, tyname(v), Th::done(V::Ty(Rc::new(q))));
        }
        if n < c.params.len() {
            return V::TyClo(Rc::new(TyClo { p: c.p, env: inner, params: c.params[n..].to_vec(), body: c.body }));
        }
        match self.eval(c.p, &inner, c.body) {
            r if n < types.len() => self.ty_apply_v(p, env, r, &types[n..]),
            r => r,
        }
    }

    /// Whether the type abstraction `e` must keep its type arguments: its
    /// body applies GENMAP_KEYS or GENMAP_VALUES (the key order), EQUAL,
    /// EQUAL_LIST or a GenMap insert, lookup or delete (refused at a type
    /// holding a recursive type's placeholder, issue #113), or a global that
    /// needs them, at a type that names a type variable. Every other type
    /// abstraction is evaluated with its types ignored, as before #74.
    fn needs_types(&self, p: P<'a>, e: &'a lf::Expr) -> bool {
        use lf::expr::Sum as S;
        let at = e as *const lf::Expr as usize;
        if let Some(b) = self.ty_needs.borrow().get(&at) {
            return *b;
        }
        let Some(S::TyAbs(a)) = &e.sum else { return false };
        let mut found = false;
        if let Some(body) = a.body.as_deref() {
            p.walk_expr(body, &mut |x| {
                if found {
                    return;
                }
                let Some(S::TyApp(t)) = &x.sum else { return };
                let Some(h) = t.expr.as_deref().map(|h| p.expr(h)) else { return };
                found = match &h.sum {
                    Some(S::Builtin(b))
                        if matches!(
                            BF::try_from(*b),
                            Ok(BF::GenmapKeys
                                | BF::GenmapValues
                                | BF::Equal
                                | BF::EqualList
                                | BF::GenmapInsert
                                | BF::GenmapLookup
                                | BF::GenmapDelete)
                        ) =>
                    {
                        t.types.first().is_some_and(|t| lf_has_var(p, t))
                    }
                    Some(S::Val(v)) => t.types.iter().any(|t| lf_has_var(p, t)) && self.global_needs(p, v),
                    _ => false,
                };
            });
        }
        self.ty_needs.borrow_mut().insert(at, found);
        found
    }

    /// `needs_types` of a global's definition. A sort or dedup function of
    /// DA.List never needs them: `global` handles those apart.
    fn global_needs(&self, p: P<'a>, v: &'a lf::ValueId) -> bool {
        let key = p.value_ref(v).absolute(&p.id);
        if let Some(b) = self.ty_needs_global.borrow().get(&key) {
            return *b;
        }
        // A recursive global answers no while its own answer is pending,
        // and a global that asked during that time keeps the answer it got:
        // a wrong no drops a listing as generic, never mis-orders it.
        self.ty_needs_global.borrow_mut().insert(key.clone(), false);
        let r = !is_sorting(&key)
            && self
                .w
                .value(p, v)
                .and_then(|(vp, def)| def.expr.as_ref().map(|e| (vp, vp.expr(e))))
                .is_some_and(|(vp, e)| self.needs_types(vp, e));
        self.ty_needs_global.borrow_mut().insert(key, r);
        r
    }

    /// A DA.List sort or dedup function on a list that is not fully
    /// concrete: a call of the Quint helper that ports its algorithm
    /// (`sort_helpers`), with the Daml comparator run on two fresh symbolic
    /// values as a Quint lambda. Issue #70; the definitions are in
    /// `DA/List.daml` (digital-asset/daml, read 2026-12-17). `all` holds the
    /// function's arguments: the `Ord` dictionary or the comparator, the key
    /// function of the `On` forms, and the list.
    fn sort_q(&self, name: &str, all: &[Th<'a>]) -> V<'a> {
        let kind = match name {
            "sort" | "sortBy" | "sortOn" => 0,
            "dedupSort" | "dedupSortBy" => 1,
            "dedup" | "dedupBy" | "dedupOn" => 2,
            "unique" | "uniqueBy" | "uniqueOn" => 3,
            _ => return V::Opaque(format!("sorting with {name}")),
        };
        // `dedup` sorts the elements paired with their index (`{ e, i }`),
        // so its comparator reads `.e`.
        let lam = match self.sort_cmp(name, all, if kind == 2 { ".e" } else { "" }) {
            Ok(l) => l,
            Err(v) => return v,
        };
        let xs = match self.force(&all[all.len() - 1]) {
            f @ V::Fail(_) => return f,
            l => match self.qv(l) {
                Ok(Some(q)) => q,
                Ok(None) => return V::Opaque("a list that may fail".into()),
                Err(e) => return V::Opaque(e),
            },
        };
        // The comparator built Daml's `Ordering` values, so its Quint type
        // is declared by now. A model with two daml-prim packages has two
        // such types: the one whose constructors the comparator names, or
        // the only one.
        let ords: Vec<[String; 3]> = {
            let ty = self.types.borrow();
            let mut is: Vec<usize> = ty
                .by_key
                .iter()
                .filter_map(|(k, r)| match r {
                    Ok(i) if k.1 == "GHC.Types" && k.2 == "Ordering" => Some(*i),
                    _ => None,
                })
                .collect();
            is.sort();
            is.dedup();
            is.into_iter().map(|i| ["LT", "EQ", "GT"].map(|c| ty.ctor(i, c))).collect()
        };
        let named: Vec<&[String; 3]> = ords.iter().filter(|o| o.iter().any(|c| names(&lam, c))).collect();
        let [lt, eq, gt] = match (named.as_slice(), ords.as_slice()) {
            ([o], _) => (*o).clone(),
            ([], [o]) => o.clone(),
            ([], []) => return V::Opaque("a sort comparator without Daml's Ordering".into()),
            _ => return V::Opaque("a sort comparator whose Ordering type is ambiguous".into()),
        };
        // The calls nest the helpers here, not in helpers of their own:
        // Quint infers a pure effect for the list of a `def` that passes it
        // on to another `def`, and the list reads the state.
        let q = match kind {
            0 => format!("daSortBy({xs}, {lam}, {gt})"),
            1 => format!("daGroupHeads(daSortBy({xs}, {lam}, {gt}), {lam}, {eq})"),
            // `dedupBy`: index, `dedupSortBy`, re-sort by index.
            2 => format!(
                "daSortBy(daGroupHeads(daSortBy({xs}.foldl([], (acc, x) => acc.append({{ e: x, i: acc.length() }})), \
                 {lam}, {gt}), {lam}, {eq}), (p, q) => if (p.i < q.i) {lt} else if (p.i == q.i) {eq} else {gt}, {gt})\
                 .foldl([], (acc, p) => acc.append(p.e))"
            ),
            // `uniqueBy`: `dedupBy` keeps one element per group of the
            // sorted list; the index plays no part in the comparisons.
            _ => format!("(daGroupHeads(daSortBy({xs}, {lam}, {gt}), {lam}, {eq}).length() == {xs}.length())"),
        };
        self.helpers.set(true);
        V::Q(q)
    }

    /// The Daml comparator of a sort or dedup function as a Quint lambda,
    /// run on two fresh symbolic values (their field `field`, if any).
    fn sort_cmp(&self, name: &str, all: &[Th<'a>], field: &str) -> Result<String, V<'a>> {
        let (a, b) = (self.fresh("sa"), self.fresh("sb"));
        let qa = Th::done(V::Q(format!("{a}{field}")));
        let qb = Th::done(V::Q(format!("{b}{field}")));
        // `compare` of an `Ord` dictionary: its `m_compare` field, applied
        // to `()` first, as Daml-LF passes class methods.
        let compare = |dict: &Th<'a>| match self.force(dict) {
            V::Rec(fs) => match fs.iter().find(|(n, _)| n == "m_compare") {
                Some((_, c)) => self.apply(self.force(c), vec![Th::done(V::Unit)]),
                None => V::Opaque("an Ord dictionary without compare".into()),
            },
            V::Opaque(r) => V::Opaque(r),
            _ => V::Opaque("an Ord dictionary that is not a record".into()),
        };
        self.in_cmp.set(self.in_cmp.get() + 1);
        let r = if name.ends_with("By") {
            self.apply(self.force(&all[0]), vec![qa, qb])
        } else if name.ends_with("On") {
            let f = self.force(&all[1]);
            let (ka, kb) = (self.apply(f.clone(), vec![qa]), self.apply(f, vec![qb]));
            self.apply(compare(&all[0]), vec![Th::done(ka), Th::done(kb)])
        } else {
            self.apply(compare(&all[0]), vec![qa, qb])
        };
        let cmp = self.qv(r);
        self.in_cmp.set(self.in_cmp.get() - 1);
        match cmp {
            Ok(Some(q)) => Ok(format!("({a}, {b}) => {q}")),
            Ok(None) => Err(V::Opaque("a sort comparator that fails".into())),
            Err(e) => Err(V::Opaque(e)),
        }
    }

    /// Whether a value holds no symbolic part: every list in it known to
    /// the end, every element concrete.
    fn concrete(&self, v: &V<'a>, depth: usize) -> bool {
        if depth > 200 {
            return false;
        }
        match v {
            V::Int(_) | V::Num(..) | V::Text(_) | V::Bool(_) | V::Unit | V::Enum(..) => true,
            V::Nil | V::None_ => true,
            V::Rec(fs) => fs.iter().all(|(_, t)| self.concrete(&self.force(t), depth + 1)),
            V::Variant(_, _, t) | V::Some_(t) => self.concrete(&self.force(t), depth + 1),
            V::Cons(h, t) => {
                self.concrete(&self.force(h), depth + 1) && self.concrete(&self.force(t), depth + 1)
            }
            _ => false,
        }
    }

    /// The number of known elements at the front of a list.
    fn list_len(&self, v: &V<'a>) -> usize {
        let mut cur = v.clone();
        let mut n = 0;
        while let V::Cons(_, t) = cur {
            n += 1;
            cur = self.force(&t);
        }
        n
    }

    /// Whether `v` is a list whose length is known (at most `max`).
    fn known_length(&self, v: V<'a>, max: usize) -> bool {
        let mut cur = v;
        for _ in 0..=max {
            match cur {
                V::Nil => return true,
                V::Cons(_, t) => cur = self.force(&t),
                _ => return false,
            }
        }
        false
    }

    fn case(&self, p: P<'a>, env: &Env<'a>, s: V<'a>, alts: &'a [lf::CaseAlt]) -> V<'a> {
        if !self.tick() {
            return V::Opaque("evaluation budget exhausted".into());
        }
        use lf::case_alt::Sum as A;
        let body = |a: &'a lf::CaseAlt, env: &Env<'a>| match a.body.as_ref() {
            Some(b) => self.eval(p, env, b),
            None => V::Opaque("alternative without body".into()),
        };
        match s {
            V::Opaque(r) if self.any_value && !is_limit(&r) => {
                self.any_alt(p, env, r, alts)
            }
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
                let has_bool = alts.iter().any(|a| matches!(a.sum.as_ref(), Some(A::BuiltinCon(c)) if matches!(lf::BuiltinCon::try_from(*c), Ok(lf::BuiltinCon::ConTrue | lf::BuiltinCon::ConFalse))));
                match (
                    find(lf::BuiltinCon::ConTrue).filter(|_| has_bool),
                    find(lf::BuiltinCon::ConFalse).filter(|_| has_bool),
                ) {
                    (Some(t), Some(f)) => {
                        let mk = |a: &'a lf::CaseAlt| match a.body.as_ref() {
                            Some(b) => Th::todo(p, env, b),
                            None => Th::done(V::Opaque("alternative without body".into())),
                        };
                        V::Ite(q, mk(t), mk(f))
                    }
                    _ => match self.case_sym(p, env, &q, alts) {
                        V::Opaque(r) if self.any_value && !is_limit(&r) => {
                            self.any_alt(p, env, r, alts)
                        }
                        v => v,
                    },
                }
            }
            s => {
                for a in alts {
                    let hit: Option<Env<'a>> = match (a.sum.as_ref(), &s) {
                        (Some(A::Default(_)), _) => Some(env.clone()),
                        (Some(A::BuiltinCon(c)), v) => {
                            let ok = matches!(
                                (lf::BuiltinCon::try_from(*c), v),
                                (Ok(lf::BuiltinCon::ConTrue), V::Bool(true))
                                    | (Ok(lf::BuiltinCon::ConFalse), V::Bool(false))
                                    | (Ok(lf::BuiltinCon::ConUnit), V::Unit)
                            );
                            ok.then(|| env.clone())
                        }
                        (Some(A::Variant(x)), V::Variant(_, n, t)) => {
                            (p.id(x.variant_interned_str) == *n)
                                .then(|| extend(env, p.id(x.binder_interned_str), t.clone()))
                        }
                        (Some(A::Enum(x)), V::Enum(_, n)) => {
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

impl<'w, 'a> Ev<'w, 'a> {
    /// A pattern match on a symbolic value: a chain of `Ite`s, one per
    /// alternative, whose binders read the matched parts with Quint
    /// operators. Lists are unrolled at most `lists.symbolic` deep.
    fn case_sym(&self, p: P<'a>, env: &Env<'a>, q: &str, alts: &'a [lf::CaseAlt]) -> V<'a> {
        use lf::case_alt::Sum as A;
        // (condition, environment) per alternative, up to the first default.
        let mut arms: Vec<(Option<String>, Env<'a>, &'a lf::CaseAlt)> = Vec::new();
        let mut exhaustive = false;
        let mut seen_ctors: Vec<String> = Vec::new();
        let mut ctor_total = usize::MAX;
        let mut kinds = (false, false); // (empty-like, nonempty-like) seen
                                        // Index of a cons alternative cut off at the unrolling bound.
        let mut cut: Option<usize> = None;
        for a in alts {
            let Some(sum) = a.sum.as_ref() else {
                return V::Opaque("alternative without pattern".into());
            };
            let arm: (Option<String>, Env<'a>) = match sum {
                A::Default(_) => {
                    exhaustive = true;
                    (None, env.clone())
                }
                A::BuiltinCon(c) => match lf::BuiltinCon::try_from(*c) {
                    Ok(lf::BuiltinCon::ConTrue) => (Some(q.to_string()), env.clone()),
                    Ok(lf::BuiltinCon::ConFalse) => (Some(format!("not({q})")), env.clone()),
                    _ => (None, env.clone()),
                },
                A::Variant(x) => {
                    let key = p.tycon(x.con.as_ref()).absolute(&p.id);
                    let con = p.id(x.variant_interned_str);
                    let i = match self.named(&key) {
                        Ok(i) => i,
                        Err(e) => return V::Opaque(e),
                    };
                    let (c, unit, total, abs, dead) = {
                        let ty = self.types.borrow();
                        let d = ty.decl(i);
                        let payload = d.ctors.iter().find(|(n, _)| *n == con).map(|(_, t)| t);
                        (
                            ty.ctor(i, &con),
                            payload == Some(&QTy::Unit),
                            d.ctors.len(),
                            payload.is_some_and(has_abstract),
                            payload.and_then(|t| self.dead_cid(&ty, t)),
                        )
                    };
                    // In a recursive variant (issue #113), a payload is drawn
                    // from the model's domain of its type. A contract id no
                    // modelled template can have is `-1` there, a known value
                    // standing in for an unknown one (a coerced id would never
                    // match a contract), so the payload stays unknown instead.
                    let abs = abs || (dead.is_some() && self.is_recursive(&key));
                    ctor_total = total;
                    if !seen_ctors.contains(&con) {
                        seen_ctors.push(con);
                    }
                    let (pat, get) = if unit {
                        (c.clone(), V::Unit)
                    } else if abs {
                        // A payload that holds the recursive type itself, or
                        // a contract id as above (issue #113): its contents
                        // are unknown.
                        let why = match dead {
                            Some(d) => format!("{d} inside the recursive data type {}", key.2),
                            None => format!("recursive data type {}", key.2),
                        };
                        (format!("{c}(_)"), V::Opaque(why))
                    } else {
                        let v = self.fresh("m");
                        (
                            format!("{c}(_)"),
                            V::Q(format!(
                                "(match {q} {{ | {c}({v}) => Set({v}) | _ => Set() }}).getOnlyElement()"
                            )),
                        )
                    };
                    (
                        Some(format!("(match {q} {{ | {pat} => true | _ => false }})")),
                        extend(env, p.id(x.binder_interned_str), Th::done(get)),
                    )
                }
                A::Enum(x) => {
                    let key = p.tycon(x.con.as_ref()).absolute(&p.id);
                    let con = p.id(x.constructor_interned_str);
                    let c = match self.ctor_q(&Some(key.clone()), &con, None) {
                        Ok(c) => c,
                        Err(e) => return V::Opaque(e),
                    };
                    if let Ok(i) = self.named(&key) {
                        ctor_total = self.types.borrow().decl(i).ctors.len();
                    }
                    if !seen_ctors.contains(&con) {
                        seen_ctors.push(con);
                    }
                    (Some(format!("({q} == {c})")), env.clone())
                }
                A::Nil(_) => {
                    kinds.0 = true;
                    (Some(format!("({q}.length() == 0)")), env.clone())
                }
                A::Cons(x) => {
                    kinds.1 = true;
                    if self.depth_bounded(q) {
                        // Longer lists are left out of the model (see `bounded`).
                        self.bounded.set(true);
                        cut = Some(arms.len());
                    }
                    let e = extend(
                        env,
                        p.id(x.var_head_interned_str),
                        Th::done(V::Q(format!("{q}.head()"))),
                    );
                    (
                        Some(format!("({q}.length() > 0)")),
                        extend(
                            &e,
                            p.id(x.var_tail_interned_str),
                            Th::done(V::Q(format!("{q}.tail()"))),
                        ),
                    )
                }
                A::OptionalNone(_) => {
                    kinds.0 = true;
                    (Some(format!("({q}.size() == 0)")), env.clone())
                }
                A::OptionalSome(x) => {
                    kinds.1 = true;
                    (
                        Some(format!("({q}.size() > 0)")),
                        extend(
                            env,
                            p.id(x.var_body_interned_str),
                            Th::done(V::Q(format!("{q}.getOnlyElement()"))),
                        ),
                    )
                }
            };
            let stop = arm.0.is_none();
            arms.push((arm.0, arm.1, a));
            if stop {
                break;
            }
        }
        if kinds.0 && kinds.1 || seen_ctors.len() == ctor_total {
            exhaustive = true;
        }
        let mk = |e: &Env<'a>, a: &'a lf::CaseAlt| match a.body.as_ref() {
            Some(b) => Th::todo(p, e, b),
            None => Th::done(V::Opaque("alternative without body".into())),
        };
        let mk = |i: usize, e: &Env<'a>, a: &'a lf::CaseAlt| {
            if cut == Some(i) {
                Th::done(V::Fail(UNROLL_CUT.into()))
            } else {
                mk(e, a)
            }
        };
        let mut arms = arms.into_iter().enumerate().rev();
        let mut acc = match (exhaustive, arms.next()) {
            (_, None) => return V::Fail("no matching case alternative".into()),
            // The last alternative of an exhaustive match needs no test.
            (true, Some((i, (_, e, a)))) => mk(i, &e, a),
            (false, Some((i, (c, e, a)))) => match c {
                Some(c) => Th::done(V::Ite(
                    c,
                    mk(i, &e, a),
                    Th::done(V::Fail("no matching case alternative".into())),
                )),
                None => mk(i, &e, a),
            },
        };
        for (i, (c, e, a)) in arms {
            acc = match c {
                Some(c) => Th::done(V::Ite(c, mk(i, &e, a), acc)),
                None => mk(i, &e, a),
            };
        }
        self.force(&acc)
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

struct Tmpl<'a> {
    key: Key,
    /// Quint name of the record type; the map is `<name>_acs`.
    name: String,
    p: P<'a>,
    def: &'a lf::DefTemplate,
    fields: Vec<(String, QTy)>,
    /// Issue #34: the paths (`.a.b`) of list fields the template's `ensure`
    /// requires to be empty (see `ensure_nil`).
    nil_facts: Vec<String>,
}

#[derive(Clone, PartialEq)]
enum Step {
    Guard(String),
    Let(String, String),
    /// `nondet name = set.oneOf()`: a value the model does not compute
    /// (--any-value).
    Nondet(String, String),
}

#[derive(Clone)]
struct Tx {
    steps: Vec<Step>,
    /// Current value of each template's contract map.
    maps: BTreeMap<usize, String>,
    created: u32,
    /// Contract ids whose visibility to the submitters is already guarded.
    seen: Vec<String>,
    /// What new contract ids count from: `nextCid` when empty; after or
    /// inside a fold (issue #57), an expression that adds the creates the
    /// fold made.
    cbase: String,
    /// Where the current loop step ran its rest (`V::LoopRest`): the
    /// number of steps, creates and the maps at that point (issue #57).
    marks: Vec<(usize, u32, BTreeMap<usize, String>)>,
}

impl Tx {
    /// A path made of `steps`, with no contract maps changed or created.
    fn new(steps: Vec<Step>) -> Tx {
        Tx { steps, maps: BTreeMap::new(), created: 0, seen: vec![], cbase: String::new(), marks: vec![] }
    }

    /// The id the next create takes, and the ids so far (`nextCid + n`).
    fn next_cid(&self) -> String {
        if self.cbase.is_empty() {
            format!("nextCid + {}", self.created)
        } else {
            format!("{} + {}", self.cbase, self.created)
        }
    }

    fn guard(&mut self, g: String) {
        if g != "true" {
            self.steps.push(Step::Guard(g));
        }
    }

    /// Weakens the guards added since `mark` to `(unless or g)`, for guards
    /// that only apply in one branch of a conditional.
    fn cond_guards(&mut self, mark: usize, unless: &str) {
        for s in &mut self.steps[mark..] {
            if let Step::Guard(g) = s {
                *g = format!("({unless} or {g})");
            }
        }
    }
}

/// `Ok(None)` means the path is infeasible (the transaction is rejected).
type R<T> = Result<Option<T>, String>;

struct Gen<'w, 'a> {
    ev: Ev<'w, 'a>,
    tmpls: Vec<Tmpl<'a>>,
    fresh: Cell<u32>,
    /// Templates the translation needed but the model does not have.
    missing: RefCell<Vec<Key>>,
    /// Path splits in the current action.
    forks: Cell<usize>,
    /// Whether a merged fork may write a part of different forms whole
    /// (issue #87), and whether the current attempt at an action tried to
    /// (set before `qv` runs, whether or not the join then succeeds).
    joins_whole: Cell<bool>,
    joined_whole: Cell<bool>,
    /// Shared nondeterministic domains: (type, Quint set expression).
    doms: RefCell<Vec<(QTy, String)>>,
    /// The parties that submit the transaction, as a Quint set.
    submitters: &'static str,
    /// The accumulators of the loops `fold_loop` is running (issue #57).
    loops: RefCell<Vec<String>>,
    /// Guards that start one implementer's path of an interface dispatch
    /// inside a loop step, and the contract id dispatched on (issue #57).
    dispatch: RefCell<HashMap<String, String>>,
    /// --any-value: replace values the evaluator cannot compute by a
    /// nondeterministic value instead of leaving the action out.
    any_value: bool,
    /// Merge forks whose branches add only guards (off with --no-merge).
    merge_paths: bool,
    /// Sizes of PARTIES and AMOUNTS, to estimate domain sizes.
    n_parties: u64,
    n_amounts: u64,
    /// The last round of `generate`: templates still missing were cut off.
    import_cut: bool,
    /// What the current action approximated (--any-value).
    approx: RefCell<Vec<String>>,
}

impl<'w, 'a> Gen<'w, 'a> {
    /// Whether an action that failed after a merged fork tried to write a
    /// part whole (issue #87) is translated again without such joins, as
    /// before #87: a part written whole can make the action larger, and an
    /// operation that needs a concrete value (text concatenation, say) can
    /// no longer read it, so #87 must lose no action that translated before.
    /// Switches the joins off, and clears the cached globals, which may hold
    /// a budget error from a global forced when the fuel ran out.
    fn retry_unjoined<T>(&self, res: &Result<T, String>) -> bool {
        let again = res.is_err() && self.joins_whole.get() && self.joined_whole.get();
        if again {
            self.joins_whole.set(false);
            self.ev.globals.borrow_mut().clear();
        }
        again
    }

    /// Whether an action that met a limit is translated again as before
    /// issue #70 (`Ev::no_sort`). A helper call repeats the sorted list and
    /// the comparator, so an action that fit before can pass a limit. With
    /// no `--any-value`, a cached global may hold a helper's call from an
    /// earlier action, so any limit counts once a helper has been written.
    fn retry_unsorted<T>(&self, res: &Result<T, String>) -> bool {
        matches!(res, Err(e) if is_limit(e))
            && (self.ev.sorted.get() || self.ev.exploded.get() || self.ev.helpers.get())
    }

    /// With --any-value, a value the evaluator could not compute (for
    /// `why`) becomes a nondeterministic value from `set`: the model can
    /// then do everything the ledger can, and possibly more. Limits on the
    /// translation itself are not approximated.
    fn any_of(&self, tx: &mut Tx, set: String, why: &str) -> Option<String> {
        if !self.any_value || is_limit(why) {
            return None;
        }
        let v = self.fresh("any");
        tx.steps.push(Step::Nondet(v.clone(), set));
        let mut a = self.approx.borrow_mut();
        if !a.iter().any(|x| x == why) {
            a.push(why.to_string());
        }
        Some(v)
    }

    /// Declare the evaluator's nondeterministic booleans at the top of the
    /// action and merge its approximation reasons into this action's.
    fn take_any(&self, nondets: &mut Vec<(String, String)>) {
        for b in self.ev.any_bools.borrow_mut().drain(..) {
            nondets.push((b, "Set(true, false)".into()));
        }
        let mut a = self.approx.borrow_mut();
        for r in self.ev.approx.borrow_mut().drain(..) {
            if !a.contains(&r) {
                a.push(r);
            }
        }
    }

    /// `to_q`, or with --any-value a nondeterministic value of type `q`.
    fn to_q_or_any(&self, tx: &mut Tx, v: V<'a>, q: &QTy) -> R<String> {
        let mark = tx.steps.len();
        match self.to_q(tx, v) {
            Err(why) => {
                tx.steps.truncate(mark);
                // A type variable has no domain: an unknown value of it
                // would disable the action, so the choice is dropped.
                if !self.any_value || is_limit(&why) || has_var(q) {
                    return Err(why);
                }
                {
                    let mut a = self.approx.borrow_mut();
                    if !a.contains(&why) {
                        a.push(why.clone());
                    }
                }
                Ok(Some(self.any_value_of(tx, q)))
            }
            r => r,
        }
    }

    /// A nondeterministic value of type `q`, one `nondet` per leaf, so that
    /// the simulator does not enumerate a product of large domains (a
    /// variant or enum still takes its whole domain).
    fn any_value_of(&self, tx: &mut Tx, q: &QTy) -> String {
        let pick = |tx: &mut Tx, set: String| {
            let v = self.fresh("any");
            tx.steps.push(Step::Nondet(v.clone(), set));
            v
        };
        match q {
            QTy::Rec(fs) => {
                let parts: Vec<String> = fs
                    .iter()
                    .map(|(n, fq)| format!("{}: {}", fname(n), self.any_value_of(tx, fq)))
                    .collect();
                format!("{{ {} }}", parts.join(", "))
            }
            QTy::List(a) => {
                // At most `lists.values` elements, like every nondeterministic
                // list: the action is listed as bounded.
                self.ev.bounded.set(true);
                let max = self.ev.lists.values;
                if max == 0 {
                    return "[]".into();
                }
                let n = pick(tx, upto(max));
                let xs: Vec<String> = (0..max).map(|_| self.any_value_of(tx, a)).collect();
                format!("[{}].slice(0, {n})", xs.join(", "))
            }
            QTy::Opt(a) => {
                let empty = pick(tx, "Set(true, false)".into());
                let x = self.any_value_of(tx, a);
                format!("(if ({empty}) Set() else Set({x}))")
            }
            QTy::Map(k, v) => {
                // At most 1 entry, like every nondeterministic map.
                self.ev.bounded.set(true);
                let empty = pick(tx, "Set(true, false)".into());
                let (x, y) = (self.any_value_of(tx, k), self.any_value_of(tx, v));
                format!("(if ({empty}) Map() else Map({x} -> {y}))")
            }
            // Any contract id the ledger could hold here, including those
            // created earlier in this transaction and archived ones; the
            // guards on its use decide whether it is active.
            QTy::Cid(_) => pick(tx, format!("0.to({})", tx.next_cid())),
            q => pick(tx, domain(self, q)),
        }
    }

    fn fresh(&self, base: &str) -> String {
        let n = self.fresh.get() + 1;
        self.fresh.set(n);
        format!("{base}{n}")
    }

    fn map(&self, tx: &Tx, ti: usize) -> String {
        tx.maps
            .get(&ti)
            .cloned()
            .unwrap_or_else(|| format!("{}_acs", self.tmpls[ti].name))
    }

    fn tmpl_of(&self, p: P<'a>, t: Option<&lf::TypeConId>) -> Result<usize, String> {
        let k = p.tycon(t).absolute(&p.id);
        self.tmpls.iter().position(|x| x.key == k).ok_or_else(|| {
            self.missing.borrow_mut().push(k.clone());
            self.not_modelled(&k)
        })
    }

    /// Why a template the code uses is not in the model. In the last round
    /// of `generate`, one that could still be loaded was cut off by the cap.
    fn not_modelled(&self, k: &Key) -> String {
        if self.import_cut && self.ev.w.template_by_key(k).is_some() {
            format!(
                "template {}:{} is not modelled (import stopped after {IMPORT_ROUNDS} rounds)",
                k.1, k.2
            )
        } else {
            format!("template {}:{} is not modelled", k.1, k.2)
        }
    }

    fn to_q(&self, tx: &mut Tx, v: V<'a>) -> R<String> {
        if !self.ev.tick() {
            return Err("evaluation budget exhausted".into());
        }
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
                        // A failure inside one branch only rejects the
                        // transaction when that branch is taken, so the
                        // guards each branch adds are conditioned on it.
                        let mark = tx.steps.len();
                        let x = self.to_q(tx, va)?;
                        tx.cond_guards(mark, &format!("not({c})"));
                        let Some(x) = x else {
                            tx.steps.truncate(mark);
                            tx.guard(format!("not({c})"));
                            return self.to_q(tx, vb);
                        };
                        let mark = tx.steps.len();
                        let y = self.to_q(tx, vb)?;
                        tx.cond_guards(mark, &c);
                        let Some(y) = y else {
                            tx.steps.truncate(mark);
                            tx.guard(c);
                            return Ok(Some(x));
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
                    parts.push(format!("{}: {q}", fname(n)));
                }
                format!("{{ {} }}", parts.join(", "))
            }
            V::Some_(t) => {
                let Some(q) = self.to_q(tx, self.ev.force(&t))? else {
                    return Ok(None);
                };
                format!("Set({q})")
            }
            V::Variant(k, c, t) => {
                let Some(q) = self.to_q(tx, self.ev.force(&t))? else {
                    return Ok(None);
                };
                self.ev.ctor_q(&k, &c, Some(q))?
            }
            v => match self.ev.qv(v)? {
                Some(q) => q,
                None => return Ok(None),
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
                    let Some(q) =
                        self.to_q_or_any(tx, V::Ite(c, Th::done(va), Th::done(vb)), &QTy::Bool)?
                    else {
                        return Ok(None);
                    };
                    tx.guard(q);
                    Ok(Some(()))
                }
            }
            v => {
                let Some(q) = self.to_q_or_any(tx, v, &QTy::Bool)? else {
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
        self.parties_of(tx, v, false)
    }

    /// `parties`, where `may_be_empty` says that an empty list is legal
    /// (observers): a symbolic list then gets no non-empty guard.
    fn parties_of(&self, tx: &mut Tx, v: V<'a>, may_be_empty: bool) -> R<String> {
        let mut out = Vec::new();
        let mut cur = v;
        loop {
            match cur {
                V::Nil => break,
                V::Cons(h, t) => {
                    let Some(q) = self.to_q_or_any(tx, self.ev.force(&h), &QTy::Str)? else {
                        return Ok(None);
                    };
                    if !out.contains(&q) {
                        out.push(q);
                    }
                    if out.len() > 100 {
                        return Err("party list longer than 100".into());
                    }
                    cur = self.ev.force(&t);
                }
                V::Fail(_) => return Ok(None),
                V::Opaque(r) => return self.any_parties(tx, out, r),
                other => {
                    // A symbolic list (or a conditional one): its elements as a set.
                    let mark = tx.steps.len();
                    let l = match self.to_q(tx, other) {
                        Ok(Some(l)) => l,
                        Ok(None) => return Ok(None),
                        // A conditional list with an unknown branch, such as
                        // `if c then [] else <unknown>` (Splice's parties
                        // read from metadata): the whole rest is unknown.
                        // Any other reason that is not a limit is treated
                        // the same way, as `to_q_or_any` does for values.
                        Err(r) => {
                            tx.steps.truncate(mark);
                            return self.any_parties(tx, out, r);
                        }
                    };
                    let (acc, x) = (self.ev.fresh("ps"), self.ev.fresh("p"));
                    let rest = format!("{l}.foldl(Set(), ({acc}, {x}) => {acc}.union(Set({x})))");
                    let set = if out.is_empty() {
                        rest
                    } else {
                        format!("Set({}).union({rest})", out.join(", "))
                    };
                    if !may_be_empty {
                        tx.guard(format!("({set} != Set())"));
                    }
                    return Ok(Some(set));
                }
            }
        }
        if out.is_empty() {
            return Ok(None);
        }
        Ok(Some(format!("Set({})", out.join(", "))))
    }

    /// The parties `out` and an unknown rest: with --any-value, any
    /// non-empty set of parties joins them. The rest may really be empty:
    /// with a non-empty `out`, a set of one of its own parties covers that.
    /// With an empty `out`, an empty list of signatories or controllers
    /// aborts in Daml anyway, and empty observers are covered because
    /// `stakeholders` unites the observers with the non-empty signatories,
    /// so the set may be one of the signatories.
    fn any_parties(&self, tx: &mut Tx, out: Vec<String>, r: String) -> R<String> {
        let any = "PARTIES.powerset().exclude(Set(Set()))".to_string();
        let Some(ps) = self.any_of(tx, any, &r) else {
            return Err(r);
        };
        Ok(Some(if out.is_empty() {
            ps
        } else {
            format!("Set({}).union({ps})", out.join(", "))
        }))
    }

    /// The submitting participant must know every contract the transaction
    /// uses: one of the submitters is a stakeholder, unless DISCLOSED
    /// (explicit disclosure). Contracts created earlier in the same
    /// transaction (ids from `nextCid` on) are known anyway, and the
    /// exercised contract (`self`) is checked once at the top. That relies
    /// on no other contract id rendering as `self`: argument leaves are
    /// `a_...` and fresh names are `c`/`f`/`x` plus a number. Each contract id
    /// is guarded once per path.
    fn visible(&self, tx: &mut Tx, c: &str, stk: &str) {
        if c != "self" && !tx.seen.iter().any(|x| x == c) {
            tx.seen.push(c.to_string());
            tx.guard(format!(
                "(DISCLOSED or {c} >= nextCid or {stk}.exists(p => {}.contains(p)))",
                self.submitters
            ));
        }
    }

    /// Issue #34: `this` names a contract of template `ti` read from the
    /// ledger, so the list fields its `ensure` makes empty are `[]`.
    fn stored(&self, ti: usize, this: &str) {
        let mut k = self.ev.known_nil.borrow_mut();
        for f in &self.tmpls[ti].nil_facts {
            k.insert(format!("{this}{f}"));
        }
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
        let Some(o) = self.parties_of(tx, o, true)? else {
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
        let fields = &self.tmpls[ti].fields;
        let q = match payload {
            // Field by field, so that --any-value only replaces what it must.
            V::Rec(fs) if self.any_value && fs.len() == fields.len() => {
                let mut parts = Vec::new();
                for ((n, t), (_, fq)) in fs.iter().zip(fields.iter()) {
                    let Some(x) = self.to_q_or_any(&mut tx, self.ev.force(t), fq)? else {
                        return Ok(vec![]);
                    };
                    parts.push(format!("{}: {x}", fname(n)));
                }
                format!("{{ {} }}", parts.join(", "))
            }
            v => {
                let Some(q) = self.to_q_or_any(&mut tx, v, &QTy::Rec(fields.clone()))? else {
                    return Ok(vec![]);
                };
                q
            }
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
        let cid = format!("({})", tx.next_cid());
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
        let cid_ty = QTy::Cid(Some(self.tmpls[ti].key.clone()));
        let Some(c) = self.to_q_or_any(&mut tx, cid, &cid_ty)? else {
            return Ok(vec![]);
        };
        let cur = self.map(&tx, ti);
        tx.guard(format!("{cur}.keys().contains({c})"));
        let r = self.fresh("f");
        tx.steps
            .push(Step::Let(r.clone(), format!("{cur}.get({c})")));
        self.stored(ti, &r);
        let Some(stk) = self.stakeholders(&mut tx, ti, &r)? else {
            return Ok(vec![]);
        };
        tx.guard(format!("{stk}.exists(p => {auth}.contains(p))"));
        self.visible(&mut tx, &c, &stk);
        Ok(vec![(tx, V::Q(r))])
    }

    fn exercise(
        &self,
        tx: Tx,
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
        self.exercise_choice(tx, ti, t.p, ch, None, cid, arg, auth)
    }

    /// Exercise `ch` on a contract of template `ti`. `cp` is the package
    /// that defines the choice; `iface` is set for an interface choice.
    #[allow(clippy::too_many_arguments)]
    fn exercise_choice(
        &self,
        mut tx: Tx,
        ti: usize,
        cp: P<'a>,
        ch: &'a lf::TemplateChoice,
        iface: Option<&'a lf::DefInterface>,
        cid: V<'a>,
        arg: Th<'a>,
        auth: &str,
    ) -> Result<Vec<(Tx, V<'a>)>, String> {
        let t = &self.tmpls[ti];
        let cid_ty = QTy::Cid(Some(t.key.clone()));
        let Some(c) = self.to_q_or_any(&mut tx, cid, &cid_ty)? else {
            return Ok(vec![]);
        };
        let cur = self.map(&tx, ti);
        tx.guard(format!("{cur}.keys().contains({c})"));
        let r = self.fresh("x");
        tx.steps
            .push(Step::Let(r.clone(), format!("{cur}.get({c})")));
        self.stored(ti, &r);
        let mut env = match iface {
            None => self.tmpl_env(ti, &r),
            Some(idef) => extend(
                &None,
                cp.id(idef.param_interned_str),
                Th::done(V::Iface(t.key.clone(), Th::done(V::Q(r.clone())))),
            ),
        };
        env = extend(
            &env,
            cp.id(ch.self_binder_interned_str),
            Th::done(V::Q(c.clone())),
        );
        if let Some(a) = &ch.arg_binder {
            env = extend(&env, cp.id(a.var_interned_str), arg);
        }
        let ev_in = |e: Option<&'a lf::Expr>| match e {
            Some(e) => self.ev.eval(cp, &env, e),
            None => V::Nil,
        };
        if c != "self" && !tx.seen.contains(&c) {
            let Some(stk) = self.stakeholders(&mut tx, ti, &r)? else {
                return Ok(vec![]);
            };
            self.visible(&mut tx, &c, &stk);
        }
        let ctrl = ev_in(ch.controllers.as_ref());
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
        let body = ev_in(ch.update.as_ref());
        self.run(tx, body, &auth2)
    }

    /// Modelled templates that implement the interface.
    fn implementers(&self, i: &Key) -> Vec<usize> {
        (0..self.tmpls.len())
            .filter(|&ti| self.ev.implements(&self.tmpls[ti].key, i))
            .collect()
    }

    /// Merges the two paths of a fork on `c` whose branches change the ledger
    /// (issue #46). Two `val`s replace the fork: `ok`, each branch's guards
    /// gating its `val`s as on a path (`if (g) rest else false`), and `j`, a
    /// tuple of each branch's new contract maps and the parts of its value
    /// that name `val`s bound in the branch. The path guards `ok` before
    /// anything reads `j`, so `j` is only built for a branch whose guards all
    /// hold, so that every `get` it makes finds its key. `j` leaves out the
    /// `ok`s of forks merged inside the branch, so nested merges repeat each
    /// branch's `val`s once per enclosing fork, not twice. A tuple
    /// cannot carry the guard itself: Quint builds a tuple's every element,
    /// so a `get` on a missing key would fail instead of disabling the
    /// action. Needs one path per branch, no `nondet` in either, and values
    /// of the same shape where they name branch `val`s (see `join_val`).
    /// Contract ids only need to be fresh, so the branch with fewer creates
    /// skips the ids the other one used; `seen` keeps the contracts both
    /// branches have seen.
    fn merge_effects(
        &self,
        c: &str,
        base: &Tx,
        (ra, ma): (&[(Tx, V<'a>)], usize),
        (rb, mb): (&[(Tx, V<'a>)], usize),
    ) -> Result<Option<(Tx, V<'a>)>, String> {
        let ([(ta, va)], [(tb, vb)]) = (ra, rb) else {
            return Ok(None);
        };
        // A loop step's rest (issue #57) must have run before the fork on
        // both sides, or not at all.
        if ta.marks != base.marks || tb.marks != base.marks {
            return Ok(None);
        }
        let (sa, sb) = (&ta.steps[ma..], &tb.steps[mb..]);
        let mut locals = Vec::new();
        for s in sa.iter().chain(sb) {
            match s {
                Step::Nondet(..) => return Ok(None),
                Step::Let(v, _) => locals.push(v.clone()),
                Step::Guard(_) => {}
            }
        }
        let mut keys: Vec<usize> = ta.maps.keys().chain(tb.maps.keys()).copied().collect();
        keys.sort_unstable();
        keys.dedup();
        keys.retain(|ti| ta.maps.get(ti) != base.maps.get(ti) || tb.maps.get(ti) != base.maps.get(ti));
        let j = self.fresh("j");
        let mut elems: Vec<(String, String)> =
            keys.iter().map(|&ti| (self.map(ta, ti), self.map(tb, ti))).collect();
        // After a fold in a branch (issue #57) the next contract id names
        // that branch's `val`s, so it is carried out like a map.
        let cid_at = (ta.cbase != base.cbase || tb.cbase != base.cbase).then(|| {
            elems.push((ta.next_cid(), tb.next_cid()));
            elems.len()
        });
        let force = |t: &Th<'a>| self.ev.force(t);
        // A part `join_val` cannot split is written with `qv` in its branch
        // (issue #87). A limit met there is the action's limit; any other
        // failure only leaves the fork unmerged, as before.
        let limit = RefCell::new(None);
        let render = |v: &V<'a>| {
            if !self.joins_whole.get() {
                return None;
            }
            self.joined_whole.set(true);
            match self.ev.qv(v.clone()) {
                Ok(q) => q,
                Err(e) => {
                    if is_limit(&e) {
                        limit.borrow_mut().get_or_insert(e);
                    }
                    None
                }
            }
        };
        let joined = join_val(&force, c, &j, va, vb, &locals, &mut elems, 8, &render);
        if let Some(e) = limit.into_inner() {
            return Err(e);
        }
        let Some(v) = joined else {
            return Ok(None);
        };
        let guarded = |s: &[Step]| s.iter().any(|x| matches!(x, Step::Guard(_)));
        let mut m = base.clone();
        if (guarded(sa) || guarded(sb)) && !elems.is_empty() {
            // Issue #100: a fork with guards and effects is written once,
            // as `r = if (c) <branch a> else <branch b>`, each branch
            // ending in `(true, Set(<its maps>))`, or `(false, Set())`
            // where a guard fails. The maps are read only after the guard
            // on `r._1`, so `getOnlyElement` never meets the empty set and
            // no guard sits inside a tuple (#51's QNT507). Before, the
            // branches were written twice, in an `ok` val and a `j` val,
            // and twice again at every level of nested merges.
            if elems.len() == 1 {
                // Quint has no one-element tuple.
                elems.push(("0".into(), "0".into()));
            }
            let tuple = |x: Vec<&String>| format!("({})", x.into_iter().cloned().collect::<Vec<_>>().join(", "));
            let leaf = |t: String| format!("(true, Set({t}))");
            let la = leaf(tuple(elems.iter().map(|e| &e.0).collect()));
            let lb = leaf(tuple(elems.iter().map(|e| &e.1).collect()));
            let (r, ok) = (self.fresh("r"), self.fresh("ok"));
            let fail = "(false, Set())";
            m.steps.push(Step::Let(
                r.clone(),
                format!("if ({c}) {} else {}", render_branch(sa, &la, fail), render_branch(sb, &lb, fail)),
            ));
            m.steps.push(Step::Let(ok.clone(), format!("{r}._1")));
            m.guard(ok);
            m.steps.push(Step::Let(j.clone(), format!("{r}._2.getOnlyElement()")));
            for (i, &ti) in keys.iter().enumerate() {
                m.maps.insert(ti, format!("{j}._{}", i + 1));
            }
            m.created = ta.created.max(tb.created);
            if let Some(k) = cid_at {
                m.cbase = format!("{j}._{k}");
                m.created = 0;
            }
            m.seen = ta.seen.iter().filter(|x| tb.seen.contains(x)).cloned().collect();
            return Ok(Some((m, v)));
        }
        if guarded(sa) || guarded(sb) {
            let ok = self.fresh("ok");
            let side = |s: &[Step]| if guarded(s) { render_branch(s, "true", "false") } else { "true".into() };
            m.steps.push(Step::Let(ok.clone(), format!("if ({c}) {} else {}", side(sa), side(sb))));
            m.guard(ok);
        }
        if !elems.is_empty() {
            if elems.len() == 1 {
                // Quint has no one-element tuple.
                elems.push(("0".into(), "0".into()));
            }
            let tuple = |x: Vec<&String>| format!("({})", x.into_iter().cloned().collect::<Vec<_>>().join(", "));
            let leaf_a = tuple(elems.iter().map(|e| &e.0).collect());
            let leaf_b = tuple(elems.iter().map(|e| &e.1).collect());
            let lets = |s: &[Step], leaf: &str| {
                // Only the `val`s: the guards are `ok`'s, and so are the
                // `ok` vals of forks merged inside the branch.
                let l: Vec<Step> = s
                    .iter()
                    .filter(|x| matches!(x, Step::Let(v, _) if !is_ok_val(v)))
                    .cloned()
                    .collect();
                render_branch(&l, leaf, "")
            };
            m.steps.push(Step::Let(j.clone(), format!("if ({c}) {} else {}", lets(sa, &leaf_a), lets(sb, &leaf_b))));
        }
        for (i, &ti) in keys.iter().enumerate() {
            m.maps.insert(ti, format!("{j}._{}", i + 1));
        }
        m.created = ta.created.max(tb.created);
        if let Some(k) = cid_at {
            m.cbase = format!("{j}._{k}");
            m.created = 0;
        }
        m.seen = ta.seen.iter().filter(|x| tb.seen.contains(x)).cloned().collect();
        Ok(Some((m, v)))
    }

    fn run(&self, mut tx: Tx, v: V<'a>, auth: &str) -> Result<Vec<(Tx, V<'a>)>, String> {
        use lf::update::Sum as U;
        match v {
            V::Fail(_) => Ok(vec![]),
            V::Opaque(r) => Err(r),
            V::Ite(c, a, b) => {
                // Issue #100: only a fork that keeps both of its sides
                // counts (below); one whose other side aborts adds a guard,
                // not a path.
                if self.forks.get() >= 16 * MAX_PATHS {
                    return Err(format!("more than {MAX_PATHS} paths"));
                }
                if tx
                    .steps
                    .iter()
                    .map(|s| match s {
                        Step::Guard(g) => g.len(),
                        Step::Let(a, b) | Step::Nondet(a, b) => a.len() + b.len(),
                    })
                    .sum::<usize>()
                    > 50 * MAX_EXPR
                {
                    return Err("translation too large".into());
                }
                let pre = tx.steps.len();
                let base = tx.clone();
                let mut t2 = tx.clone();
                tx.guard(c.clone());
                t2.guard(format!("not({c})"));
                let (ma, mb) = (tx.steps.len(), t2.steps.len());
                let ra = self.run(tx, self.ev.force(&a), auth)?;
                let rb = self.run(t2, self.ev.force(&b), auth)?;
                if !ra.is_empty() && !rb.is_empty() {
                    self.forks.set(self.forks.get() + 1);
                }
                if self.merge_paths {
                    if let Some(m) = merge_guard_only(&c, pre, (&ra, ma), (&rb, mb)) {
                        return Ok(vec![m]);
                    }
                    if let Some(m) = self.merge_effects(&c, &base, (&ra, ma), (&rb, mb))? {
                        return Ok(vec![m]);
                    }
                }
                let mut out = ra;
                out.extend(rb);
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
                    Some(U::ExerciseInterface(x)) => {
                        let ikey = p.tycon(x.interface.as_ref()).absolute(&p.id);
                        let cname = p.id(x.choice_interned_str);
                        let (ip, idef) = self
                            .ev
                            .w
                            .interface_by_key(&ikey)
                            .ok_or_else(|| format!("interface {} not in the DAR", ikey.2))?;
                        let ch = idef
                            .choices
                            .iter()
                            .find(|c| ip.id(c.name_interned_str) == cname)
                            .ok_or_else(|| format!("interface choice {cname} not found"))?;
                        let impls = self.implementers(&ikey);
                        if impls.is_empty() {
                            self.missing
                                .borrow_mut()
                                .extend(self.ev.w.implementers_of(&ikey));
                            return Err(format!("no modelled template implements {}", ikey.2));
                        }
                        let Some(c) = self.to_q(&mut tx, ev(&x.cid))? else {
                            return Ok(vec![]);
                        };
                        let arg = match x.arg.as_deref() {
                            Some(a) => Th::todo(p, &env, a),
                            None => Th::done(V::Unit),
                        };
                        let mut out = Vec::new();
                        // One path per implementing template; contract ids are unique.
                        for ti in impls {
                            let mut t2 = tx.clone();
                            self.dispatch_guard(&mut t2, ti, &c);
                            if let Some(g) = x.guard.as_deref() {
                                let cur = self.map(&t2, ti);
                                t2.guard(format!("{cur}.keys().contains({c})"));
                                let iv = V::Iface(
                                    self.tmpls[ti].key.clone(),
                                    Th::done(V::Q(format!("{cur}.get({c})"))),
                                );
                                let gv =
                                    self.ev.apply(self.ev.eval(p, &env, g), vec![Th::done(iv)]);
                                if self.to_guard(&mut t2, gv)?.is_none() {
                                    continue;
                                }
                            }
                            out.extend(self.exercise_choice(
                                t2,
                                ti,
                                ip,
                                ch,
                                Some(idef),
                                V::Q(c.clone()),
                                arg.clone(),
                                auth,
                            )?);
                        }
                        Ok(out)
                    }
                    Some(U::FetchInterface(x)) => {
                        let ikey = p.tycon(x.interface.as_ref()).absolute(&p.id);
                        let impls = self.implementers(&ikey);
                        if impls.is_empty() {
                            self.missing
                                .borrow_mut()
                                .extend(self.ev.w.implementers_of(&ikey));
                            return Err(format!("no modelled template implements {}", ikey.2));
                        }
                        let Some(c) = self.to_q(&mut tx, ev(&x.cid))? else {
                            return Ok(vec![]);
                        };
                        let mut out = Vec::new();
                        for ti in impls {
                            let mut t2 = tx.clone();
                            self.dispatch_guard(&mut t2, ti, &c);
                            for (t2, v) in self.fetch(t2, ti, V::Q(c.clone()), auth)? {
                                out.push((t2, V::Iface(self.tmpls[ti].key.clone(), Th::done(v))));
                            }
                        }
                        Ok(out)
                    }
                    Some(U::CreateInterface(x)) => match ev(&x.expr) {
                        V::Iface(k, payload) => {
                            let ti =
                                self.tmpls.iter().position(|t| t.key == k).ok_or_else(|| {
                                    self.missing.borrow_mut().push(k.clone());
                                    self.not_modelled(&k)
                                })?;
                            self.create(tx, ti, self.ev.force(&payload), auth)
                        }
                        V::Fail(_) => Ok(vec![]),
                        V::Opaque(r) => Err(r),
                        _ => Err("create through an interface of a non-interface value".into()),
                    },
                    Some(U::GetTime(_)) => {
                        self.ev.uses_now.set(true);
                        Ok(vec![(tx, V::Q("now".into()))])
                    }
                    Some(U::LedgerTimeLt(x)) => {
                        self.ev.uses_now.set(true);
                        match self.ev.qv(self.ev.eval(p, &env, x))? {
                            Some(t) => Ok(vec![(tx, V::Q(format!("(now < {t})")))]),
                            None => Ok(vec![]),
                        }
                    }
                    Some(other) => Err(format!("{} updates", update_kind(other))),
                    None => Err("empty update".into()),
                }
            }
            V::Loop(lp) => {
                // A failed attempt leaves the fork count as it found it, so
                // the unrolled run gets the whole path limit (#57 review).
                let forks = self.forks.get();
                if let Some(out) = self.fold_loop(&tx, &lp, auth)? {
                    return Ok(out);
                }
                self.forks.set(forks);
                if lp.bounded {
                    self.ev.bounded.set(true);
                }
                self.run(tx, self.ev.force(&lp.unrolled), auth)
            }
            V::LoopRest(a) => {
                // Only the innermost loop's own rest, once per path.
                if self.loops.borrow().last() != Some(&a) || !tx.marks.is_empty() {
                    return Err(LOOP_SHAPE.into());
                }
                tx.marks.push((tx.steps.len(), tx.created, tx.maps.clone()));
                Ok(vec![(tx, V::Q(format!("{a}.v")))])
            }
            _ => Err("expected an update".into()),
        }
    }

    /// Inside a loop step (issue #57), the guard that starts one
    /// implementer's path of an interface dispatch on contract id `c`, and
    /// a record of it: no contract id is in two maps, so such paths exclude
    /// each other and `loop_body` may chain them. Outside a loop step the
    /// paths start with the same guard written by `fetch` or `exercise`, so
    /// nothing is added and the model is as before.
    fn dispatch_guard(&self, tx: &mut Tx, ti: usize, c: &str) {
        if self.loops.borrow().is_empty() {
            return;
        }
        let g = format!("{}.keys().contains({c})", self.map(tx, ti));
        self.dispatch.borrow_mut().insert(g.clone(), c.to_string());
        tx.guard(g);
    }

    /// An update loop over a symbolic list as one Quint `foldl` (issue #57,
    /// docs/design/57-loop-folds.md), or `None` to unroll it. The step runs
    /// once, on a symbolic element, with `V::LoopRest` in place of the rest
    /// of the loop, from contract maps and ids read from the fold's
    /// accumulator. Each of its paths must run the rest once, with no
    /// effect after it (the element's effects come first, as in `mapA_`)
    /// or nothing at all before it (as in `foldlA`). Where the paths part,
    /// they must part at a condition and its negation or at an interface
    /// dispatch (`loop_tree`), so that the chain of branches picks the one
    /// Daml runs. A step with a `nondet` or an `anyb` is unrolled, and so is
    /// any step whose value the fold cannot write. The errors left are the
    /// action's evaluation budget and those of running `z`, which the
    /// unrolled loop runs too.
    fn fold_loop(&self, outer: &Tx, lp: &LoopV<'a>, auth: &str) -> Result<Option<Vec<(Tx, V<'a>)>>, String> {
        let a = self.ev.fresh("acc");
        let x = self.ev.fresh("x");
        let field = |ti: usize| format!("{a}.m{ti}_");
        let mut inner = outer.clone();
        inner.steps = vec![];
        inner.marks = vec![];
        inner.created = 0;
        inner.cbase = format!("({} + {a}.n)", outer.next_cid());
        let (icbase, ocid) = (inner.cbase.clone(), outer.next_cid());
        inner.maps = (0..self.tmpls.len()).map(|ti| (ti, field(ti))).collect();
        let rest = V::LoopRest(a.clone());
        let elem = Th::done(V::Q(x.clone()));
        let args = if lp.left { vec![Th::done(rest), elem] } else { vec![elem, Th::done(rest)] };
        let step = self.ev.apply(lp.f.clone(), args);
        let anyb = self.ev.any_bools.borrow().len();
        self.loops.borrow_mut().push(a.clone());
        let ran = self.run(inner, step, auth);
        self.loops.borrow_mut().pop();
        let paths = match ran {
            Ok(p) => p,
            // The evaluation budget is the action's, not the attempt's;
            // any other failure only means the loop is unrolled.
            Err(e) if e == BUDGET => return Err(e),
            Err(_) => return Ok(None),
        };
        // A new `anyb` is one choice for the whole action, so every element
        // would take the same branch: unroll. The attempt's `anyb`s stay
        // declared (unused) rather than truncated, since a value forced
        // during the attempt may name one (#57 review).
        if self.ev.any_bools.borrow().len() != anyb || paths.is_empty() || paths.len() > MAX_PATHS {
            return Ok(None);
        }
        // Where each path runs the rest: first (nothing changes the
        // ledger before it) or last (nothing at all after it).
        let mut first = true;
        let mut last = true;
        for (t, _) in &paths {
            let [(at, created, maps)] = t.marks.as_slice() else {
                return Ok(None);
            };
            if t.steps.iter().any(|s| matches!(s, Step::Nondet(..))) {
                return Ok(None);
            }
            // First means the step does nothing before the rest, not even
            // a read: a read before it would run in another order (#57
            // review).
            first &= *at == 0 && *created == 0 && maps.iter().all(|(ti, m)| *m == field(*ti));
            last &= *at == t.steps.len() && *created == t.created && *maps == t.maps;
        }
        // The loop's value: `()` passed through (`mapA_`), the element's
        // result consed onto the rest (`mapA`), or, when the rest runs
        // first, the step's own result (`foldlA`).
        let accv = format!("{a}.v");
        let mut leaves = Vec::new();
        let kind = if last {
            let mut collect = None;
            for (_, v) in &paths {
                let c = match v {
                    V::Q(q) if *q == accv => false,
                    V::Cons(h, tl) if matches!(self.ev.force(tl), V::Q(q) if q == accv) => {
                        match fallible(self.ev.qv(self.ev.force(h)))? {
                            Some(q) => {
                                leaves.push(Some(q));
                                true
                            }
                            None => return Ok(None),
                        }
                    }
                    _ => return Ok(None),
                };
                if !c {
                    leaves.push(None);
                }
                if collect.is_some_and(|k| k != c) {
                    return Ok(None);
                }
                collect = Some(c);
            }
            if collect == Some(true) { 1 } else { 0 }
        } else if first {
            for (_, v) in &paths {
                match fallible(self.ev.qv(v.clone()))? {
                    Some(q) => leaves.push(Some(q)),
                    None => return Ok(None),
                }
            }
            2
        } else {
            return Ok(None);
        };
        // The step's own text may name `acc.v` only where it is the
        // running value.
        if kind != 2
            && (paths.iter().any(|(t, _)| t.steps.iter().any(|s| step_text(s).contains(&accv)))
                || leaves.iter().flatten().any(|q| q.contains(&accv)))
        {
            return Ok(None);
        }
        // The templates the loop changes; the others read the maps before it.
        let mut touched: Vec<usize> = paths
            .iter()
            .flat_map(|(t, _)| t.maps.iter().filter(|(ti, m)| **m != field(**ti)).map(|(ti, _)| *ti))
            .collect();
        touched.sort_unstable();
        touched.dedup();
        // The value the loop starts from: with the rest first, `z` runs
        // before the loop and its value is the first `acc.v`.
        let mut before = vec![(outer.clone(), None)];
        if kind == 2 {
            before = Vec::new();
            for (t, v) in self.run(outer.clone(), self.ev.force(&lp.z), auth)? {
                match fallible(self.ev.qv(v))? {
                    Some(q) => before.push((t, Some(q))),
                    None => return Ok(None),
                }
            }
        }
        let mut out = Vec::new();
        for (base, z0) in before {
            // The lambda's ids start where `outer`'s next id was; a `z`
            // that created contracts would collide with them (#57 review).
            if base.cbase != outer.cbase || base.created != outer.created {
                return Ok(None);
            }
            let fix = |text: &str| -> String {
                let mut r = text.to_string();
                for ti in 0..self.tmpls.len() {
                    if !touched.contains(&ti) {
                        r = r.replace(&field(ti), &self.map(&base, ti));
                    }
                }
                r
            };
            let record = |t: &Tx, leaf: &Option<String>| -> String {
                let mut fs = vec!["ok: true".to_string()];
                for &ti in &touched {
                    fs.push(format!("m{ti}_: {}", self.map(t, ti)));
                }
                // A fold or a merged fork inside the step (#57 review) moves
                // its creates into `cbase`: count them from the lambda's
                // base as the difference of the two next ids.
                if t.cbase == icbase {
                    fs.push(format!("n: {a}.n + {}", t.created));
                } else {
                    fs.push(format!("n: ({}) - ({ocid})", t.next_cid()));
                }
                match (kind, leaf) {
                    (1, Some(h)) => fs.push(format!("ys: {a}.ys.append({h})")),
                    (2, Some(v)) => fs.push(format!("v: {v}")),
                    _ => {}
                }
                fix(&format!("{{ {} }}", fs.join(", ")))
            };
            let fail = format!("{{ ...{a}, ok: false }}");
            // The tree is built on the steps as they ran, so that the
            // recorded dispatch guards are found; then the maps the loop
            // does not change are read from before it.
            let records: Vec<String> = paths.iter().zip(&leaves).map(|((t, _), leaf)| record(t, leaf)).collect();
            let refs: Vec<(&[Step], &str)> =
                paths.iter().zip(&records).map(|((t, _), l)| (t.steps.as_slice(), l.as_str())).collect();
            let Some(body) = self.loop_body(&refs, &fail) else {
                return Ok(None);
            };
            let body = fix(&format!("if (not({a}.ok)) {a} else {body}"));
            let l = &lp.list;
            let (over, param, body) = if (kind == 2) == lp.left {
                (l.clone(), x.clone(), body)
            } else {
                let i = self.ev.fresh("i");
                (
                    format!("range(0, {l}.length())"),
                    i.clone(),
                    format!("{{ val {x} = {l}.nth({l}.length() - 1 - {i}) {body} }}"),
                )
            };
            let mut init = vec!["ok: true".to_string()];
            for &ti in &touched {
                init.push(format!("m{ti}_: {}", self.map(&base, ti)));
            }
            init.push("n: 0".into());
            match (kind, &z0) {
                (1, _) => init.push("ys: List()".into()),
                (2, Some(v)) => init.push(format!("v: {v}")),
                _ => {}
            }
            let lname = self.ev.fresh("L");
            let expr = format!("{over}.foldl({{ {} }}, ({a}, {param}) => {body})", init.join(", "));
            if expr.len() > 50 * MAX_EXPR {
                // Too large as one fold: the unrolled loop may still fit.
                return Ok(None);
            }
            let mut t = base.clone();
            t.steps.push(Step::Let(lname.clone(), expr));
            t.guard(format!("{lname}.ok"));
            for &ti in &touched {
                t.maps.insert(ti, format!("{lname}.m{ti}_"));
            }
            t.cbase = format!("({} + {lname}.n)", t.next_cid());
            t.created = 0;
            match kind {
                // With the rest last, `z` runs after the loop: its value is
                // the last rest's.
                0 | 1 => {
                    for (t2, zv) in self.run(t, self.ev.force(&lp.z), auth)? {
                        let v = if kind == 0 {
                            zv
                        } else {
                            match fallible(self.ev.qv(zv))? {
                                Some(zq) if zq == "List()" => V::Q(format!("{lname}.ys")),
                                Some(zq) => V::Q(format!("{lname}.ys.concat({zq})")),
                                None => return Ok(None),
                            }
                        };
                        out.push((t2, v));
                    }
                }
                _ => out.push((t, V::Q(format!("{lname}.v")))),
            }
        }
        Ok(Some(out))
    }

    /// The paths of one loop step as one Quint expression: `loop_tree`
    /// with this generator's recorded dispatch guards and fresh names.
    fn loop_body(&self, paths: &[(&[Step], &str)], fail: &str) -> Option<String> {
        let dispatch = self.dispatch.borrow();
        loop_tree(paths, fail, &dispatch, &|b: &str| self.ev.fresh(b))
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
            if out.len() > MAX_PATHS {
                return Err(format!("more than {MAX_PATHS} paths"));
            }
        }
        Ok(out)
    }
}

/// Merges the two paths of a fork on `c` into one when each branch returns
/// one path and added only guards after its own fork guard (issue #27): the
/// guard `if (c) Ga else Gb` and the value `if c then va else vb`. `pre` is
/// the path length before the fork, `ma`/`mb` each branch's length after its
/// fork guard. Exact: a guards-only branch leaves `maps`, `created` and `seen`
/// as they were, since each of those changes comes with a `Step::Let`; the
/// merge still checks that they agree, so a future effect without a `Let`
/// keeps two paths instead of losing one branch's effect.
fn merge_guard_only<'a>(
    c: &str,
    pre: usize,
    (ra, ma): (&[(Tx, V<'a>)], usize),
    (rb, mb): (&[(Tx, V<'a>)], usize),
) -> Option<(Tx, V<'a>)> {
    let ([(ta, va)], [(tb, vb)]) = (ra, rb) else {
        return None;
    };
    let guards = |t: &Tx, m: usize| -> Option<Vec<String>> {
        t.steps[m..]
            .iter()
            .map(|s| match s {
                Step::Guard(g) => Some(g.clone()),
                _ => None,
            })
            .collect()
    };
    let (ga, gb) = (guards(ta, ma)?, guards(tb, mb)?);
    if ta.maps != tb.maps
        || ta.created != tb.created
        || ta.seen != tb.seen
        || ta.cbase != tb.cbase
        || ta.marks != tb.marks
    {
        return None;
    }
    let conj = |g: Vec<String>| match g.len() {
        0 => "true".to_string(),
        _ => format!("and {{ {} }}", g.join(", ")),
    };
    let mut m = ta.clone();
    m.steps.truncate(pre);
    if !(ga.is_empty() && gb.is_empty()) {
        m.guard(format!("(if ({c}) {} else {})", conj(ga), conj(gb)));
    }
    Some((m, V::Ite(c.to_string(), Th::done(va.clone()), Th::done(vb.clone()))))
}

/// The value of a merged fork: `if c then va else vb` where neither side
/// names a branch `val`; otherwise the two sides, of the same shape
/// (record, `Some`, variant constructor, list cell), are joined part by
/// part, and each pair of Quint expressions becomes an element of the
/// tuple `j`. A part of any other form except a record (a Numeric or text
/// literal, `[]` against a list cell, `None` against `Some`, two variant
/// constructors, a conditional value) is written whole by `render` in its
/// branch (issue #87): exact, but a list written so has an unknown length
/// for later code. `None` where two records differ in their fields, where
/// a record meets a part of another form, where `render` cannot write a
/// part, or past `depth`.
#[allow(clippy::too_many_arguments)]
fn join_val<'a>(
    force: &dyn Fn(&Th<'a>) -> V<'a>,
    c: &str,
    j: &str,
    va: &V<'a>,
    vb: &V<'a>,
    locals: &[String],
    elems: &mut Vec<(String, String)>,
    depth: u32,
    render: &dyn Fn(&V<'a>) -> Option<String>,
) -> Option<V<'a>> {
    if local_free(force, va, locals, 8) && local_free(force, vb, locals, 8) {
        return Some(V::Ite(c.to_string(), Th::done(va.clone()), Th::done(vb.clone())));
    }
    if depth == 0 {
        return None;
    }
    let sub = |a: &Th<'a>, b: &Th<'a>, elems: &mut Vec<(String, String)>| {
        join_val(force, c, j, &force(a), &force(b), locals, elems, depth - 1, render)
            .map(Th::done)
    };
    let lit = |v: &V<'a>| match v {
        V::Q(s) => Some(s.clone()),
        V::Int(i) => Some(i.to_string()),
        V::Bool(b) => Some(b.to_string()),
        V::Rec(_) => None,
        v => render(v),
    };
    Some(match (va, vb) {
        (V::Rec(fa), V::Rec(fb)) => {
            if fa.len() != fb.len() || fa.iter().zip(fb.iter()).any(|(x, y)| x.0 != y.0) {
                return None;
            }
            let mut fs = Vec::new();
            for ((n, a), (_, b)) in fa.iter().zip(fb.iter()) {
                fs.push((n.clone(), sub(a, b, elems)?));
            }
            V::Rec(Rc::new(fs))
        }
        (V::Some_(a), V::Some_(b)) => V::Some_(sub(a, b, elems)?),
        (V::Variant(k, x, a), V::Variant(_, y, b)) if x == y => {
            V::Variant(k.clone(), x.clone(), sub(a, b, elems)?)
        }
        (V::Cons(h1, t1), V::Cons(h2, t2)) => {
            let h = sub(h1, h2, elems)?;
            V::Cons(h, sub(t1, t2, elems)?)
        }
        _ => {
            let (a, b) = (lit(va)?, lit(vb)?);
            elems.push((a, b));
            V::Q(format!("{j}._{}", elems.len()))
        }
    })
}

/// Whether `v` names none of `locals` (bound in a branch, out of scope
/// after the fork). Conservative: a closure or an unevaluated update
/// counts as naming them.
fn local_free<'a>(force: &dyn Fn(&Th<'a>) -> V<'a>, v: &V<'a>, locals: &[String], depth: u32) -> bool {
    if depth == 0 {
        return false;
    }
    let th = |t: &Th<'a>| local_free(force, &force(t), locals, depth - 1);
    match v {
        V::Q(s) => !locals.iter().any(|l| names(s, l)),
        V::Int(_) | V::Num(..) | V::Text(_) | V::Bool(_) | V::Unit | V::Enum(..) | V::Nil
        | V::None_ => true,
        V::Rec(fs) => fs.iter().all(|(_, t)| th(t)),
        V::Variant(_, _, t) | V::Some_(t) | V::Iface(_, t) => th(t),
        V::Cons(a, b) => th(a) && th(b),
        V::Ite(c, a, b) => !locals.iter().any(|l| names(c, l)) && th(a) && th(b),
        _ => false,
    }
}

/// Whether `v` is the name of a merged fork's `ok` val (`ok` and a number,
/// from `fresh("ok")`; no other val is named so).
fn is_ok_val(v: &str) -> bool {
    v.strip_prefix("ok").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether the Quint expression `s` mentions the name `n` as a whole word.
fn names(s: &str, n: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    s.match_indices(n).any(|(i, _)| {
        !s[..i].chars().next_back().is_some_and(word)
            && !s[i + n.len()..].chars().next().is_some_and(word)
    })
}

/// The paths of one loop step as one Quint expression (issue #57): a
/// shared prefix once, gated as `render_branch` gates it, and where the
/// paths part, a `val` per branch chained on their `ok`. They may part
/// only at `c` and `not(c)`, or at an interface dispatch (a guard in
/// `dispatch`, one per implementer, on the same contract id); anything
/// else is `None`.
fn loop_tree(
    paths: &[(&[Step], &str)],
    fail: &str,
    dispatch: &HashMap<String, String>,
    fresh: &dyn Fn(&str) -> String,
) -> Option<String> {
    if let [(steps, leaf)] = paths {
        return Some(render_branch(steps, leaf, fail));
    }
    let first = paths[0].0;
    let n = (0..first.len())
        .take_while(|&i| paths.iter().all(|(s, _)| s.get(i) == Some(&first[i])))
        .count();
    if n > 0 {
        let rest: Vec<(&[Step], &str)> = paths.iter().map(|(s, l)| (&s[n..], *l)).collect();
        let inner = loop_tree(&rest, fail, dispatch, fresh)?;
        return Some(render_branch(&first[..n], &inner, fail));
    }
    let Some(Step::Guard(c)) = first.first() else {
        return None;
    };
    // An interface dispatch: one branch per implementer, each starting
    // with its recorded guard on the same contract id.
    let cid = dispatch.get(c).cloned();
    if let Some(cid) = cid {
        let mut groups: Vec<(&String, Vec<(&[Step], &str)>)> = Vec::new();
        for (s, l) in paths {
            let Some(Step::Guard(g)) = s.first() else { return None };
            if dispatch.get(g) != Some(&cid) {
                return None;
            }
            match groups.iter_mut().find(|(h, _)| *h == g) {
                Some((_, v)) => v.push((*s, *l)),
                None => groups.push((g, vec![(*s, *l)])),
            }
        }
        let mut vals = String::new();
        let mut names = Vec::new();
        for (_, g) in &groups {
            let b = fresh("b");
            let _ = write!(vals, "val {b} = {} ", loop_tree(g, fail, dispatch, fresh)?);
            names.push(b);
        }
        let last = names.pop()?;
        let chain = names.iter().rev().fold(last, |acc, b| format!("if ({b}.ok) {b} else {acc}"));
        return Some(format!("{{ {vals}{chain} }}"));
    }
    let not_c = format!("not({c})");
    let (mut ga, mut gb) = (Vec::new(), Vec::new());
    for (s, l) in paths {
        match s.first() {
            Some(Step::Guard(g)) if g == c => ga.push((*s, *l)),
            Some(Step::Guard(g)) if *g == not_c => gb.push((*s, *l)),
            _ => return None,
        }
    }
    if gb.is_empty() {
        return None;
    }
    let (ba, bb) = (fresh("b"), fresh("b"));
    Some(format!(
        "{{ val {ba} = {} val {bb} = {} if ({ba}.ok) {ba} else {bb} }}",
        loop_tree(&ga, fail, dispatch, fresh)?,
        loop_tree(&gb, fail, dispatch, fresh)?
    ))
}

/// The fold attempt's view of a `qv` result: a value it cannot write is
/// `None` (unroll instead), except the action's evaluation budget.
fn fallible(r: Result<Option<String>, String>) -> Result<Option<String>, String> {
    match r {
        Err(e) if e == BUDGET => Err(e),
        Err(_) => Ok(None),
        ok => ok,
    }
}

/// A loop step whose shape a fold cannot take (issue #57).
const LOOP_SHAPE: &str = "a loop step a fold cannot take";

/// The Quint text of a step.
fn step_text(s: &Step) -> &str {
    match s {
        Step::Guard(g) => g,
        Step::Let(_, e) | Step::Nondet(_, e) => e,
    }
}

/// One branch of a merged fork (issue #46) as a Quint expression: each run
/// of guards gates the rest as `if (..) rest else fail`, each run of `val`s
/// opens a block, and `leaf` ends it.
fn render_branch(steps: &[Step], leaf: &str, fail: &str) -> String {
    match steps.first() {
        None => leaf.to_string(),
        Some(Step::Guard(_)) => {
            let gs: Vec<&str> = steps
                .iter()
                .map_while(|s| match s {
                    Step::Guard(g) => Some(g.as_str()),
                    _ => None,
                })
                .collect();
            let cond = match gs.as_slice() {
                [g] => g.to_string(),
                _ => format!("and {{ {} }}", gs.join(", ")),
            };
            format!(
                "(if ({cond}) {} else {fail})",
                render_branch(&steps[gs.len()..], leaf, fail)
            )
        }
        Some(_) => {
            let mut s = String::from("{ ");
            let mut n = 0;
            for st in steps {
                match st {
                    Step::Let(v, e) => {
                        let _ = write!(s, "val {v} = {e} ");
                    }
                    Step::Nondet(v, e) => {
                        let _ = write!(s, "nondet {v} = {e}.oneOf() ");
                    }
                    Step::Guard(_) => break,
                }
                n += 1;
            }
            let _ = write!(s, "{} }}", render_branch(&steps[n..], leaf, fail));
            s
        }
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
    /// Values that nondeterministic Int and Numeric arguments range over,
    /// as decimal text (`"0"`, `"0.5"`). Int arguments take the whole ones.
    pub amounts: Vec<String>,
    pub source: String,
    /// A second submitter per transaction (`coActor`).
    pub multi_party: bool,
    /// Replace values the evaluator cannot compute by nondeterministic ones.
    pub any_value: bool,
    /// File names of the further DARs given for implementers (`--with`).
    pub with: Vec<String>,
    /// Merge the two paths of a fork whose branches add only guards
    /// (issue #27); false is `--no-merge`.
    pub merge_paths: bool,
    /// Write update loops over symbolic lists as Quint folds (issue #57);
    /// false is `--no-fold`.
    pub fold_loops: bool,
    /// `--max-list N`: every list bound (issue #54); `None` keeps the
    /// defaults.
    pub max_list: Option<usize>,
    /// Write calls of functions outside the SDK packages as calls of Quint
    /// `pure def`s (issue #104); false is `--no-defs`.
    pub defs: bool,
    /// Tests only (the hidden `--all-defs`): write every call the rules
    /// of exactness allow as a def, the SDK's, class methods' and short
    /// ones included, so that tests can run defs through authorization.
    pub all_defs: bool,
}

pub struct Output {
    pub module_name: String,
    pub text: String,
    pub actions: Vec<String>,
    pub skipped: Vec<(String, String)>,
    /// Translated actions with their number of paths, for coverage reports.
    pub translated: Vec<(String, usize)>,
    /// Quint names of templates taken from other packages of the DAR.
    pub imported: Vec<String>,
    /// Translated actions that leave out paths with long lists.
    pub bounded: Vec<String>,
    /// Actions where --any-value replaced values, with the reasons.
    pub approximated: Vec<(String, Vec<String>)>,
    /// Each modelled template's Quint type name and its fields' Daml types,
    /// for `lfaudit lean` (#125).
    pub templates: Vec<TemplateFields>,
}

/// A template's Quint record type and the Daml type of each field.
pub struct TemplateFields {
    /// Quint name of the record type; the map is `<name>_acs`.
    pub name: String,
    /// Quint field name and Daml type, in the record's order.
    pub fields: Vec<(String, FieldKind)>,
}

/// The Daml type of a template field, as far as `lfaudit lean` needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldKind {
    /// `Numeric n`, stored in the model as an int at scale `NUM_SCALE`.
    Numeric(u32),
    Int,
    Party,
    Text,
    Other,
}

/// The kind of each field of a template's record type, read from Daml-LF.
fn field_kinds(w: &World, key: &Key) -> Vec<(String, FieldKind)> {
    use lf::def_data_type::DataCons as D;
    use lf::r#type::Sum as T;
    let Some((owner, dt)) = w.data_type_by_key(key) else { return Vec::new() };
    let Some(D::Record(r)) = dt.data_cons.as_ref() else { return Vec::new() };
    r.fields
        .iter()
        .map(|f| {
            let name = fname(&owner.id(f.field_interned_str));
            let kind = f.r#type.as_ref().map_or(FieldKind::Other, |t| {
                // `Numeric n` is either a builtin with its argument or an
                // application of the builtin to `n`.
                let mut args: Vec<&lf::Type> = Vec::new();
                let mut head = owner.ty(t);
                while let Some(T::Tapp(a)) = head.sum.as_ref() {
                    match (a.lhs.as_deref(), a.rhs.as_deref()) {
                        (Some(l), Some(rhs)) => {
                            args.push(rhs);
                            head = owner.ty(l);
                        }
                        _ => return FieldKind::Other,
                    }
                }
                match head.sum.as_ref() {
                    Some(T::Builtin(b)) => {
                        use lf::BuiltinType as B;
                        let all: Vec<&lf::Type> = b.args.iter().chain(args.iter().rev().copied()).collect();
                        match lf::BuiltinType::try_from(b.builtin) {
                            Ok(B::Numeric) => match all.first().map(|a| owner.ty(a).sum.as_ref()) {
                                Some(Some(T::Nat(n))) if *n >= 0 => FieldKind::Numeric(*n as u32),
                                _ => FieldKind::Other,
                            },
                            Ok(B::Int64) => FieldKind::Int,
                            Ok(B::Party) => FieldKind::Party,
                            Ok(B::Text) => FieldKind::Text,
                            _ => FieldKind::Other,
                        }
                    }
                    _ => FieldKind::Other,
                }
            });
            (name, kind)
        })
        .collect()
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

// The set of values of a type, for nondeterministic choices.
// Compound domains are defined once, as `val DOMn`, so nested types do
// not repeat their element domains.
fn domain(g: &Gen, q: &QTy) -> String {
    if matches!(
        q,
        QTy::Str
            | QTy::Int
            | QTy::Num
            | QTy::Time
            | QTy::Bool
            | QTy::Unit
            | QTy::Cid(_)
            | QTy::Abstract(_)
    ) {
        return domain_raw(g, q);
    }
    if let Some(i) = g.doms.borrow().iter().position(|(t, _)| t == q) {
        return format!("DOM{i}");
    }
    let e = domain_raw(g, q);
    let mut d = g.doms.borrow_mut();
    d.push((q.clone(), e));
    format!("DOM{}", d.len() - 1)
}

fn domain_raw(g: &Gen, q: &QTy) -> String {
    let ty = g.ev.types.borrow();
    let set = |parts: Vec<String>| {
        let mut it = parts.into_iter();
        let first = it.next().unwrap_or_else(|| "Set()".into());
        it.fold(first, |acc, p| format!("{acc}.union({p})"))
    };
    match q {
        QTy::Str => "PARTIES".into(),
        QTy::Int => "AMOUNTS".into(),
        QTy::Num => "NUMS".into(),
        QTy::Time => "TIMES".into(),
        QTy::Bool => "Set(true, false)".into(),
        QTy::Unit => "Set(())".into(),
        // Ids of a template the model does not track never match a contract.
        QTy::Cid(k) => match k
            .as_ref()
            .and_then(|k| g.tmpls.iter().find(|t| t.key == *k))
        {
            Some(t) => format!("{}_acs.keys()", t.name),
            None => {
                // An interface: the ids of every modelled template implementing it.
                let impls: Vec<String> = match k {
                    Some(k) => g
                        .tmpls
                        .iter()
                        .filter(|t| g.ev.implements(&t.key, k))
                        .map(|t| format!("{}_acs.keys()", t.name))
                        .collect(),
                    None => vec![],
                };
                if impls.is_empty() {
                    "Set(-1)".into()
                } else {
                    set(impls)
                }
            }
        },
        QTy::Rec(fs) if fs.len() == 1 => {
            let x = g.ev.fresh("r");
            format!(
                "{}.map({x} => {{ {}: {x} }})",
                domain(g, &fs[0].1),
                fname(&fs[0].0)
            )
        }
        QTy::Rec(fs) => {
            let x = g.ev.fresh("r");
            format!(
                "tuples({}).map({x} => {{ {} }})",
                fs.iter()
                    .map(|f| domain(g, &f.1))
                    .collect::<Vec<_>>()
                    .join(", "),
                fs.iter()
                    .enumerate()
                    .map(|(i, f)| format!("{}: {x}._{}", fname(&f.0), i + 1))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
        QTy::Opt(a) => {
            let x = g.ev.fresh("o");
            format!("Set(Set()).union({}.map({x} => Set({x})))", domain(g, a))
        }
        QTy::List(a) => {
            // Every list of at most `lists.values` elements.
            let d = domain(g, a);
            let mut out = "Set([])".to_string();
            for k in 1..=g.ev.lists.values {
                let x = g.ev.fresh("l");
                let part = if k == 1 {
                    format!("{d}.map({x} => [{x}])")
                } else {
                    format!(
                        "tuples({}).map({x} => [{}])",
                        vec![d.as_str(); k].join(", "),
                        (1..=k).map(|i| format!("{x}._{i}")).collect::<Vec<_>>().join(", ")
                    )
                };
                out = format!("{out}.union({part})");
            }
            out
        }
        QTy::Map(k, v) => {
            let x = g.ev.fresh("e");
            format!(
                "Set(Map()).union(tuples({}, {}).map({x} => Map({x}._1 -> {x}._2)))",
                domain(g, k),
                domain(g, v)
            )
        }
        QTy::Named(i, args) => {
            let d = ty.decl(*i);
            let sub: HashMap<String, QTy> =
                d.params.iter().cloned().zip(args.iter().cloned()).collect();
            let ctors: Vec<(String, QTy)> = d
                .ctors
                .iter()
                .map(|(c, t)| (ty.ctor(*i, c), subst(t, &sub)))
                .collect();
            drop(ty);
            set(ctors
                .into_iter()
                .map(|(c, t)| {
                    if t == QTy::Unit {
                        format!("Set({c})")
                    } else {
                        let x = g.ev.fresh("v");
                        format!("{}.map({x} => {c}({x}))", domain(g, &t))
                    }
                })
                .collect())
        }
        QTy::Var(_) => "Set()".into(),
        QTy::Abstract(n) => format!("Set({})", quote(&format!("<{n}>"))),
    }
}

/// Domains up to this many values are enumerated as a whole.
const LARGE_DOMAIN: u64 = 1000;

/// Whether a value of type `q` can hold a list. A choice or create argument
/// of such a type is picked from lists of at most `lists.values` elements
/// (`leaf_expr`, or the whole domain when it is small), so the action leaves
/// out longer lists and is listed as bounded (#58).
fn has_list(g: &Gen, q: &QTy) -> bool {
    holds_list(&g.ev.types.borrow(), q, 0)
}

/// `has_list` over the declarations in `ty`. A recursive type below its
/// unfolded level is `Abstract`, one placeholder value, and holds no list;
/// its unfolded level can (issue #113).
fn holds_list(ty: &Types, q: &QTy, depth: u32) -> bool {
    // A deep type is only a deeply nested one (recursion is `Abstract`);
    // count it as holding a list rather than walk on.
    if depth > 16 {
        return true;
    }
    match q {
        QTy::List(_) => true,
        QTy::Rec(fs) => fs.iter().any(|(_, t)| holds_list(ty, t, depth + 1)),
        QTy::Opt(a) => holds_list(ty, a, depth + 1),
        QTy::Map(k, v) => holds_list(ty, k, depth + 1) || holds_list(ty, v, depth + 1),
        QTy::Named(i, args) => {
            let d = ty.decl(*i);
            let sub: HashMap<String, QTy> = d.params.iter().cloned().zip(args.iter().cloned()).collect();
            d.ctors.iter().any(|(_, t)| holds_list(ty, &subst(t, &sub), depth + 1))
        }
        _ => false,
    }
}

/// An estimate of how many values `domain(q)` has (saturating).
fn card(g: &Gen, q: &QTy) -> u64 {
    let ty = g.ev.types.borrow();
    fn go(ty: &Types, g: &Gen, q: &QTy, depth: u32) -> u64 {
        if depth > 8 {
            return u64::MAX;
        }
        let c = |q: &QTy| go(ty, g, q, depth + 1);
        match q {
            QTy::Str => g.n_parties,
            QTy::Int | QTy::Num => g.n_amounts,
            QTy::Time => 3,
            QTy::Bool => 2,
            QTy::Unit | QTy::Abstract(_) => 1,
            QTy::Cid(_) => 8,
            QTy::Var(_) => 0,
            QTy::Rec(fs) => fs.iter().fold(1u64, |acc, (_, t)| acc.saturating_mul(c(t))),
            QTy::Opt(a) => c(a).saturating_add(1),
            QTy::List(a) => {
                // 1 + x + x^2 + ... + x^values
                let x = c(a);
                let mut sum = 0u64;
                for _ in 0..=g.ev.lists.values {
                    sum = sum.saturating_mul(x).saturating_add(1);
                }
                sum
            }
            QTy::Map(k, v) => c(k).saturating_mul(c(v)).saturating_add(1),
            QTy::Named(i, args) => {
                let d = ty.decl(*i);
                let sub: HashMap<String, QTy> =
                    d.params.iter().cloned().zip(args.iter().cloned()).collect();
                d.ctors.iter().fold(0u64, |acc, (_, t)| {
                    acc.saturating_add(c(&subst(t, &sub)).max(1))
                })
            }
        }
    }
    go(&ty, g, q, 0)
}

/// Issue #105: writes several paths as one action, the steps a group of
/// paths starts with once, then `any` over what follows. `all { g, any { A,
/// B } }` allows the same transitions as `any { all { g, A }, all { g, B }
/// }`, and the same for a `val` or a `nondet` before the `any`: a shared
/// step is the same text in each path, after the same steps, so it means the
/// same in each.
fn render_tree(paths: &[(&[Step], Vec<String>)], ind: usize) -> String {
    if let [(steps, assigns)] = paths {
        return render(steps, assigns, ind);
    }
    // The steps every path starts with.
    let first = paths[0].0;
    let n = (0..first.len())
        .take_while(|&i| paths.iter().all(|(s, _)| s.get(i) == Some(&first[i])))
        .count();
    if n > 0 {
        let rest: Vec<(&[Step], Vec<String>)> =
            paths.iter().map(|(s, a)| (&s[n..], a.clone())).collect();
        return render_prefix(&first[..n], ind, &|i| render_tree(&rest, i));
    }
    // No common step: one branch per first step, in the order the paths
    // come; a path with no step left is a branch of its own.
    let mut groups: Vec<Vec<(&[Step], Vec<String>)>> = Vec::new();
    for (s, a) in paths {
        let at = s.first().and_then(|f| {
            groups
                .iter()
                .position(|g| g[0].0.first() == Some(f))
        });
        match at {
            Some(k) => groups[k].push((s, a.clone())),
            None => groups.push(vec![(s, a.clone())]),
        }
    }
    let pad = " ".repeat(ind);
    let pad2 = " ".repeat(ind + 2);
    let mut b = String::from("any {\n");
    for g in &groups {
        let _ = writeln!(b, "{pad2}{},", render_tree(g, ind + 2));
    }
    let _ = write!(b, "{pad}}}");
    b
}

/// `steps` (not empty) as `render` writes them, followed by the action
/// `rest` writes at the indentation it is given.
fn render_prefix(steps: &[Step], ind: usize, rest: &dyn Fn(usize) -> String) -> String {
    let pad = " ".repeat(ind);
    let pad2 = " ".repeat(ind + 2);
    let guard = matches!(steps[0], Step::Guard(_));
    let n = steps
        .iter()
        .take_while(|s| matches!(s, Step::Guard(_)) == guard)
        .count();
    let tail = |i: usize| {
        if n == steps.len() {
            rest(i)
        } else {
            render_prefix(&steps[n..], i, rest)
        }
    };
    let mut s = String::new();
    if guard {
        s.push_str("all {\n");
        for st in &steps[..n] {
            if let Step::Guard(g) = st {
                let _ = writeln!(s, "{pad2}{g},");
            }
        }
        let _ = write!(s, "{pad2}{},\n{pad}}}", tail(ind + 2));
    } else {
        s.push_str("{\n");
        for st in &steps[..n] {
            match st {
                Step::Let(v, e) => {
                    let _ = writeln!(s, "{pad2}val {v} = {e}");
                }
                Step::Nondet(v, e) => {
                    let _ = writeln!(s, "{pad2}nondet {v} = {e}.oneOf()");
                }
                Step::Guard(_) => {}
            }
        }
        let _ = write!(s, "{pad2}{}\n{pad}}}", tail(ind + 2));
    }
    s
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
        Some(Step::Let(..) | Step::Nondet(..)) => {
            let n = steps
                .iter()
                .take_while(|s| matches!(s, Step::Let(..) | Step::Nondet(..)))
                .count();
            let mut s = String::from("{\n");
            for st in &steps[..n] {
                match st {
                    Step::Let(v, e) => {
                        let _ = writeln!(s, "{pad2}val {v} = {e}");
                    }
                    Step::Nondet(v, e) => {
                        let _ = writeln!(s, "{pad2}nondet {v} = {e}.oneOf()");
                    }
                    Step::Guard(_) => {}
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

/// Generate the model. Templates of other (non-SDK) packages in the DAR,
/// or in a `--with` DAR, are added when a choice of the model creates,
/// fetches or exercises them, or implements an interface the model uses or
/// the main package declares, for up to `IMPORT_ROUNDS` rounds.
pub fn generate<'a>(
    w: &World<'a>,
    main: &'a LoadedPackage,
    opts: &Options,
) -> Result<Output, String> {
    // Daml party ids are ASCII; `STR_RANK` relies on it (issue #70).
    if let Some(p) = opts.parties.iter().find(|p| !p.is_ascii()) {
        return Err(format!("party name {p:?} is not ASCII, as Daml party ids are"));
    }
    let mut extra: Vec<Key> = Vec::new();
    for _ in 0..IMPORT_ROUNDS {
        let (out, missing) = generate_with(w, main, opts, &extra, false)?;
        let before = extra.len();
        for k in missing {
            if !extra.contains(&k) && k.0 != main.id && w.template_by_key(&k).is_some() {
                extra.push(k);
            }
        }
        if extra.len() == before {
            return Ok(out);
        }
    }
    generate_with(w, main, opts, &extra, true).map(|r| r.0)
}

/// Rounds of adding the templates a model's code uses (`generate`).
const IMPORT_ROUNDS: usize = 8;

/// Issue #34: the list fields that the template's `ensure` requires to be
/// empty, as paths from the contract (`.a.b`). The precondition is
/// evaluated on a symbolic contract by an evaluator of its own (`ev`); the
/// conditions that hold on every way it can be `true` (`ensure_holds`) and
/// read `this.a.b.length() == 0` (Daml's `null`, or a `case` with a `[]`
/// alternative) are kept.
fn ensure_nil<'a>(ev: &Ev<'_, 'a>, t: &Tmpl<'a>) -> Vec<String> {
    let Some(pc) = t.def.precond.as_ref() else {
        return vec![];
    };
    ev.fuel.set(FUEL);
    let env = extend(&None, t.p.id(t.def.param_interned_str), Th::done(V::Q(ENSURE_THIS.into())));
    let v = ev.eval(t.p, &env, pc);
    let conds = ensure_holds(&|x| ev.force(x), &v, &Cell::new(ENSURE_WORK)).unwrap_or_default();
    nil_paths(&conds)
}

/// What a list cut at its bound evaluates to (`V::Fail`, so that the path
/// is left out): a limit of the evaluator, not an error of Daml.
const BOUND_CUT: &str = "bound";
const UNROLL_CUT: &str = "list longer than the unrolling bound";

/// The name the contract has while `ensure_nil` evaluates its `ensure`.
const ENSURE_THIS: &str = "ensure_this";

/// How many values `ensure_holds` looks at, at most.
const ENSURE_WORK: u32 = 10_000;

/// The conditions that hold on every way `v` can be `true`, or `None` when
/// it never can (`false`, or an error). A list cut at its bound may be a way
/// to `true` on longer lists, so it claims nothing. `left` bounds the work:
/// past it, nothing more is claimed.
fn ensure_holds<'a>(
    force: &dyn Fn(&Th<'a>) -> V<'a>,
    v: &V<'a>,
    left: &Cell<u32>,
) -> Option<std::collections::BTreeSet<String>> {
    if left.get() == 0 {
        return Some(Default::default());
    }
    left.set(left.get() - 1);
    match v {
        V::Fail(m) if m == BOUND_CUT || m == UNROLL_CUT => Some(Default::default()),
        V::Bool(false) | V::Fail(_) => None,
        V::Ite(c, a, b) => {
            let a = ensure_holds(force, &force(a), left).map(|mut x| {
                x.insert(c.clone());
                x
            });
            match (a, ensure_holds(force, &force(b), left)) {
                (Some(x), Some(y)) => Some(x.intersection(&y).cloned().collect()),
                (x, None) => x,
                (None, y) => y,
            }
        }
        _ => Some(Default::default()),
    }
}

/// The paths (`.a.b`) of the conditions `(ensure_this.a.b.length() == 0)`.
fn nil_paths(conds: &std::collections::BTreeSet<String>) -> Vec<String> {
    conds
        .iter()
        .filter_map(|c| c.strip_prefix(&format!("({ENSURE_THIS}"))?.strip_suffix(".length() == 0)"))
        .filter(|p| {
            p.starts_with('.')
                && p[1..].split('.').all(|f| !f.is_empty() && f.chars().all(|c| c.is_alphanumeric() || c == '_'))
        })
        .map(String::from)
        .collect()
}

/// A fresh evaluator over `w`, whose Quint type names avoid `reserved`.
fn new_ev<'w, 'a>(w: &'w World<'a>, reserved: Vec<String>, opts: &Options, any_value: bool, defs: bool) -> Ev<'w, 'a> {
    Ev {
        w,
        fuel: Cell::new(0),
        globals: RefCell::new(HashMap::new()),
        types: RefCell::new(Types {
            reserved,
            ..Types::default()
        }),
        uses_now: Cell::new(false),
        any_value,
        any_bools: RefCell::new(Vec::new()),
        fold_loops: opts.fold_loops,
        approx: RefCell::new(Vec::new()),
        bounded: Cell::new(false),
        fresh: Cell::new(0),
        any_depth: Cell::new(0),
        lists: ListBounds::new(opts.max_list),
        unknown_folds: RefCell::new(Vec::new()),
        in_cmp: Cell::new(0),
        helpers: Cell::new(false),
        defs,
        all_defs: opts.all_defs,
        pd_memo: RefCell::new(HashMap::new()),
        pd_busy: RefCell::new(HashSet::new()),
        pd_text: RefCell::new(Vec::new()),
        pd_next: Cell::new(0),
        pd_refund: Cell::new(FUEL),
        sorted: Cell::new(false),
        exploded: Cell::new(false),
        no_sort: Cell::new(false),
        ty_needs: RefCell::new(HashMap::new()),
        key_lts: RefCell::new(BTreeMap::new()),
        ty_needs_global: RefCell::new(HashMap::new()),
        known_nil: RefCell::new(HashSet::new()),
    }
}

fn generate_with<'a>(
    w: &World<'a>,
    main: &'a LoadedPackage,
    opts: &Options,
    extra: &[Key],
    import_cut: bool,
) -> Result<(Output, Vec<Key>), String> {
    let module_name = ident(&main.name());
    let mut skipped = Vec::new();

    // Templates of the main package, then the extra ones.
    let mut cands: Vec<(Key, String, &'a lf::DefTemplate, P<'a>)> = Vec::new();
    for m in &main.pkg.modules {
        let module = main.dname(m.name_interned_dname);
        for tp in &m.templates {
            let n = main.dname(tp.tycon_interned_dname);
            cands.push((
                (main.id.clone(), module.clone(), n.clone()),
                ident(&n),
                tp,
                main,
            ));
        }
    }
    for k in extra {
        if let Some((owner, tp)) = w.template_by_key(k) {
            let base = ident(&k.2);
            let mut name = base.clone();
            let mut i = 1;
            while cands.iter().any(|c| c.1 == name) {
                i += 1;
                name = format!("{base}{i}");
            }
            cands.push((k.clone(), name, tp, owner));
        }
    }
    let reserved: Vec<String> = cands
        .iter()
        .map(|c| c.1.clone())
        .chain(["Set", "List", "Int", "Bool", "Str", "Nat", "Map"].map(String::from))
        .collect();
    let ev = new_ev(w, reserved.clone(), opts, opts.any_value, opts.defs);
    let mut tmpls: Vec<Tmpl<'a>> = Vec::new();
    for (key, name, def, owner) in &cands {
        match ev.qty_con(key, vec![], 0) {
            Ok(QTy::Rec(fields)) => tmpls.push(Tmpl {
                key: key.clone(),
                name: name.clone(),
                p: owner,
                def,
                fields,
                nil_facts: Vec::new(),
            }),
            Ok(_) => skipped.push((
                format!("create {}", ident(&key.2)),
                "template not modelled: payload is not a record with fields".into(),
            )),
            Err(e) => {
                skipped.push((
                    format!("create {}", ident(&key.2)),
                    format!("template not modelled: {e}"),
                ));
                for c in &def.choices {
                    skipped.push((
                        format!("{}.{}", ident(&key.2), owner.id(c.name_interned_str)),
                        format!("template not modelled: {e}"),
                    ));
                }
            }
        }
    }

    // Issue #34: what each template's `ensure` says about its list fields,
    // found by a separate evaluator, so that nothing it records (types,
    // globals, defs) reaches the model.
    let facts = new_ev(w, reserved, opts, false, false);
    for t in tmpls.iter_mut() {
        t.nil_facts = ensure_nil(&facts, t);
    }

    let imported: Vec<String> = tmpls
        .iter()
        .filter(|t| t.key.0 != main.id)
        .map(|t| t.name.clone())
        .collect();
    let g = Gen {
        ev,
        tmpls,
        fresh: Cell::new(0),
        missing: RefCell::new(Vec::new()),
        forks: Cell::new(0),
        joins_whole: Cell::new(true),
        joined_whole: Cell::new(false),
        doms: RefCell::new(Vec::new()),
        loops: RefCell::new(Vec::new()),
        dispatch: RefCell::new(HashMap::new()),
        submitters: if opts.multi_party {
            "Set(actor, coActor)"
        } else {
            "Set(actor)"
        },
        any_value: opts.any_value,
        merge_paths: opts.merge_paths,
        approx: RefCell::new(Vec::new()),
        n_parties: opts.parties.len() as u64,
        n_amounts: opts.amounts.len() as u64,
        import_cut,
    };

    // Nondeterministic values for a record: one `nondet` per leaf field.
    fn leaves<'a>(g: &Gen<'_, 'a>, name: &str, q: &QTy, out: &mut Vec<(String, String)>) -> V<'a> {
        match q {
            QTy::Rec(fs) => V::Rec(Rc::new(
                fs.iter()
                    .map(|(f, t)| {
                        (
                            f.clone(),
                            Th::done(leaves(g, &format!("{name}_{f}"), t, out)),
                        )
                    })
                    .collect(),
            )),
            _ => V::Q(leaf_expr(g, name, q, false, out)),
        }
    }

    // A Quint expression for a nondeterministic value of type `q`. Small
    // types take one `nondet` over their whole domain. Lists, optionals and
    // maps whose domain would be large are built from nondeterministic
    // elements instead, so that the simulator does not enumerate a product of
    // large domains. Inside such a value (`split`), records are built field
    // by field too, so no record domain is enumerated either.
    fn leaf_expr(g: &Gen, name: &str, q: &QTy, split: bool, out: &mut Vec<(String, String)>) -> String {
        let pick = |out: &mut Vec<(String, String)>, n: String, d: String| {
            out.push((n.clone(), d));
            n
        };
        if !(split && matches!(q, QTy::Rec(_))) && card(g, q) <= LARGE_DOMAIN {
            return pick(out, name.to_string(), domain(g, q));
        }
        match q {
            QTy::Rec(fs) => format!(
                "{{ {} }}",
                fs.iter()
                    .map(|(f, t)| format!(
                        "{}: {}",
                        fname(f),
                        leaf_expr(g, &format!("{name}__{f}"), t, true, out)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            QTy::List(a) => {
                // A bound of 0 never gets here: the domain, `Set([])`, is
                // small and was picked whole above.
                let max = g.ev.lists.values;
                let n = pick(out, format!("{name}__len"), upto(max));
                let xs: Vec<String> = (0..max)
                    .map(|i| leaf_expr(g, &format!("{name}__{i}"), a, true, out))
                    .collect();
                format!("[{}].slice(0, {n})", xs.join(", "))
            }
            QTy::Opt(a) => {
                let b = pick(out, format!("{name}__none"), "Set(true, false)".into());
                let x = leaf_expr(g, &format!("{name}__some"), a, true, out);
                format!("(if ({b}) Set() else Set({x}))")
            }
            QTy::Map(k, v) => {
                let b = pick(out, format!("{name}__empty"), "Set(true, false)".into());
                let x = leaf_expr(g, &format!("{name}__k"), k, true, out);
                let y = leaf_expr(g, &format!("{name}__v"), v, true, out);
                format!("(if ({b}) Map() else Map({x} -> {y}))")
            }
            _ => pick(out, name.to_string(), domain(g, q)),
        }
    }

    // The parties that submit a transaction: `actor`, plus `coActor` with
    // --multi-party (which may be the same party).
    let multi = opts.multi_party;
    let auth: &str = if multi {
        "Set(actor, coActor)"
    } else {
        "Set(actor)"
    };

    let assigns = |tx: &Tx, label: &str| -> Vec<String> {
        let mut a = Vec::new();
        for (i, t) in g.tmpls.iter().enumerate() {
            a.push(format!("{}_acs' = {}", t.name, g.map(tx, i)));
        }
        for t in &g.tmpls {
            a.push(format!("prev_{0}_acs' = {0}_acs", t.name));
        }
        a.push(format!("nextCid' = {}", tx.next_cid()));
        a.push("lastActor' = actor".into());
        if multi {
            a.push(format!("lastActors' = {auth}"));
        }
        a.push(format!("lastAction' = {}", quote(label)));
        a
    };

    let emit =
        |label: &str, nondets: &[(String, String)], pre: Vec<Step>, paths: Vec<Tx>| -> String {
            let mut s = String::new();
            for (n, d) in nondets {
                let _ = writeln!(s, "    nondet {n} = {d}.oneOf()");
            }
            let empty = Tx::new(pre);
            let body = if paths.is_empty() {
                render(&[Step::Guard("false".into())], &assigns(&empty, label), 4)
            } else {
                // Issue #105: paths that share their first steps are
                // written as one tree, each shared step once.
                let leaves: Vec<(&[Step], Vec<String>)> =
                    paths.iter().map(|t| (&t.steps[..], assigns(t, label))).collect();
                render_tree(&leaves, 4)
            };
            let _ = writeln!(s, "    {body}");
            s
        };

    let mut translated: Vec<(String, usize)> = Vec::new();
    let trace = std::env::var_os("LFAUDIT_TRACE").is_some();
    let mut bounded: Vec<String> = Vec::new();
    let mut approximated: Vec<(String, Vec<String>)> = Vec::new();
    let mut actions = Vec::new();
    let mut bodies = String::new();

    // Top-level creates: any party may submit; signatories must be `actor`.
    for ti in 0..g.tmpls.len() {
        let t = &g.tmpls[ti];
        let label = format!("create {}", t.name);
        // The submitters are picked after the payload. When the signatories
        // are not among them the action is disabled and the simulator picks
        // again; with `actor` first, a create with a list of records ran at
        // 2 traces/s on samples/approx, with `actor` last at about 100.
        let mut nondets = vec![];
        let payload = leaves(&g, "v", &QTy::Rec(t.fields.clone()), &mut nondets);
        nondets.push(("actor".to_string(), "PARTIES".to_string()));
        if multi {
            nondets.push(("coActor".into(), "PARTIES".into()));
        }
        // As for a choice, below: again without the helpers when sorting
        // made the action meet a limit.
        let mut no_sort = false;
        let mut first = None;
        let res = loop {
            g.ev.sorted.set(false);
            g.ev.exploded.set(false);
            g.ev.no_sort.set(no_sort);
            g.ev.uses_now.set(false);
            // A payload with a list is picked from short lists only (#58).
            g.ev.bounded.set(has_list(&g, &QTy::Rec(t.fields.clone())));
            g.approx.borrow_mut().clear();
            g.ev.approx.borrow_mut().clear();
            g.ev.any_bools.borrow_mut().clear();
            g.ev.fuel.set(FUEL);
            // (Names are fresh across the module; this only keeps the set small.)
            g.ev.known_nil.borrow_mut().clear();
            g.ev.pd_refund.set(FUEL);
            // A cached global may hold an `anyb` declared in another action,
            // or a sort helper's call.
            if g.ev.any_value || no_sort {
                g.ev.globals.borrow_mut().clear();
            }
            g.forks.set(0);
            g.joined_whole.set(false);
            if trace {
                eprintln!("lfaudit: {label}");
            }
            let tx = Tx::new(vec![]);
            let res = g.create(tx, ti, payload.clone(), auth);
            if g.retry_unjoined(&res) {
                continue;
            }
            if !no_sort && g.retry_unsorted(&res) {
                first = res.err();
                no_sort = true;
                continue;
            }
            if no_sort {
                g.ev.no_sort.set(false);
                g.ev.globals.borrow_mut().clear();
            }
            g.joins_whole.set(true);
            break after_unsorted(first, res);
        };
        match res {
            Ok(paths) => {
                if g.ev.uses_now.get() {
                    nondets.push(("now".into(), "TIMES".into()));
                    g.ev.types.borrow_mut().uses_time = true;
                }
                g.take_any(&mut nondets);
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
                if g.ev.bounded.get() {
                    bounded.push(label.clone());
                }
                if !g.approx.borrow().is_empty() {
                    approximated.push((label.clone(), g.approx.borrow().clone()));
                }
                translated.push((label, npaths));
            }
            Err(e) => skipped.push((label, e)),
        }
    }

    // Choices: each template's own, then the choices of the interfaces it
    // implements (`T.I.C`).
    #[allow(clippy::type_complexity)]
    let mut work: Vec<(
        usize,
        P,
        &lf::TemplateChoice,
        Option<&lf::DefInterface>,
        String,
    )> = Vec::new();
    for ti in 0..g.tmpls.len() {
        let t = &g.tmpls[ti];
        for ch in &t.def.choices {
            let cname = t.p.id(ch.name_interned_str);
            work.push((ti, t.p, ch, None, format!("{}.{}", t.name, cname)));
        }
    }
    for ti in 0..g.tmpls.len() {
        let t = &g.tmpls[ti];
        let ikeys: Vec<Key> = t
            .def
            .implements
            .iter()
            .map(|imp| t.p.tycon(imp.interface.as_ref()).absolute(&t.p.id))
            .collect();
        let short = |k: &Key| ident(k.2.rsplit('.').next().unwrap_or(&k.2));
        for ikey in &ikeys {
            // Qualify the interface name when two of them share it
            // (`HoldingV1_Holding`, `HoldingV2_Holding`).
            let iname = if ikeys.iter().filter(|k| short(k) == short(ikey)).count() > 1 {
                ident(&format!(
                    "{}_{}",
                    ikey.1.rsplit('.').next().unwrap_or(&ikey.1),
                    short(ikey)
                ))
            } else {
                short(ikey)
            };
            let ikey = ikey.clone();
            match w.interface_by_key(&ikey) {
                Some((ip, idef)) => {
                    for ch in &idef.choices {
                        let cname = ip.id(ch.name_interned_str);
                        work.push((
                            ti,
                            ip,
                            ch,
                            Some(idef),
                            format!("{}.{}.{}", t.name, iname, cname),
                        ));
                    }
                }
                None => skipped.push((
                    format!("{}.{}", t.name, iname),
                    "interface not in the DAR".into(),
                )),
            }
        }
    }
    for (ti, cp, ch, iface, label) in work {
        let t = &g.tmpls[ti];
        if trace {
            eprintln!("lfaudit: (argument) {label}");
        }
        {
            let arg_ty = match ch.arg_binder.as_ref().and_then(|b| b.r#type.as_ref()) {
                Some(ty) => match g.ev.qty(cp, ty, &HashMap::new(), 0) {
                    Ok(q) => q,
                    Err(e) => {
                        skipped.push((label, format!("choice argument: {e}")));
                        continue;
                    }
                },
                None => QTy::Unit,
            };
            let mut nondets = vec![
                ("self".to_string(), format!("{}_acs.keys()", t.name)),
                ("actor".to_string(), "PARTIES".to_string()),
            ];
            if multi {
                nondets.push(("coActor".into(), "PARTIES".into()));
            }
            let arg = match &arg_ty {
                QTy::Unit => V::Rec(Rc::new(vec![])),
                q => leaves(&g, "a", q, &mut nondets),
            };
            // A choice whose sort helpers make it meet a limit is translated
            // again as before issue #70, so that #70 loses no choice that
            // was translated before.
            let mut no_sort = false;
            let mut first = None;
            let res = loop {
                g.ev.sorted.set(false);
                g.ev.exploded.set(false);
                g.ev.no_sort.set(no_sort);
                g.ev.uses_now.set(false);
                // An argument with a list is picked from short lists only (#58).
                g.ev.bounded.set(has_list(&g, &arg_ty));
                g.approx.borrow_mut().clear();
                g.ev.approx.borrow_mut().clear();
                g.ev.any_bools.borrow_mut().clear();
                g.ev.fuel.set(FUEL);
                // (Names are fresh across the module; this only keeps the set small.)
                g.ev.known_nil.borrow_mut().clear();
                g.ev.pd_refund.set(FUEL);
                // A cached global may also hold a sort helper's call.
                if g.ev.any_value || no_sort {
                    g.ev.globals.borrow_mut().clear();
                }
                g.forks.set(0);
                g.joined_whole.set(false);
                if trace {
                    eprintln!("lfaudit: {label}");
                }
                // The submitter must see the contract (be a stakeholder), unless
                // DISCLOSED is set (explicit disclosure / divulgence).
                let mut tx = Tx::new(vec![]);
                let this0 = format!("{}_acs.get(self)", t.name);
                let res = (|| -> Result<Vec<Tx>, String> {
                    let Some(stk) = g.stakeholders(&mut tx, ti, &this0)? else {
                        return Ok(vec![]);
                    };
                    tx.guard(if multi {
                        format!("(DISCLOSED or {auth}.exists(p => {stk}.contains(p)))")
                    } else {
                        format!("(DISCLOSED or {stk}.contains(actor))")
                    });
                    let paths = g.exercise_choice(
                        tx.clone(),
                        ti,
                        cp,
                        ch,
                        iface,
                        V::Q("self".into()),
                        Th::done(arg.clone()),
                        auth,
                    )?;
                    Ok(paths.into_iter().map(|p| p.0).collect())
                })();
                if g.retry_unjoined(&res) {
                    continue;
                }
                if !no_sort && g.retry_unsorted(&res) {
                    first = res.err();
                    no_sort = true;
                    continue;
                }
                if no_sort {
                    g.ev.no_sort.set(false);
                    g.ev.globals.borrow_mut().clear();
                }
                g.joins_whole.set(true);
                break after_unsorted(first, res);
            };
            match res {
                Ok(paths) => {
                    if g.ev.uses_now.get() {
                        nondets.push(("now".into(), "TIMES".into()));
                        g.ev.types.borrow_mut().uses_time = true;
                    }
                    g.take_any(&mut nondets);
                    let mut an = ident(&label.replace('.', "_"));
                    let base = an.clone();
                    let mut k = 1;
                    while actions.contains(&an) {
                        k += 1;
                        an = format!("{base}_{k}");
                    }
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
                    if g.ev.bounded.get() {
                        bounded.push(label.clone());
                    }
                    if !g.approx.borrow().is_empty() {
                        approximated.push((label.clone(), g.approx.borrow().clone()));
                    }
                    translated.push((label, npaths));
                }
                Err(e) => skipped.push((label, e)),
            }
        }
    }
    for m in &main.pkg.modules {
        for i in &m.interfaces {
            let ikey = (
                main.id.clone(),
                main.dname(m.name_interned_dname),
                main.dname(i.tycon_interned_dname),
            );
            if !g.tmpls.iter().any(|t| g.ev.implements(&t.key, &ikey)) {
                // Implementers elsewhere in the DAR, or in a `--with` DAR, join
                // the model on the next round of `generate`.
                g.missing.borrow_mut().extend(g.ev.w.implementers_of(&ikey));
                for c in &i.choices {
                    skipped.push((
                        format!(
                            "{}.{}",
                            main.dname(i.tycon_interned_dname),
                            main.id(c.name_interned_str)
                        ),
                        "no template in the model implements this interface".into(),
                    ));
                }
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
         // - A submitter must be a stakeholder of every contract the transaction uses (the\n\
         //   exercised one, and any it fetches or exercises), unless DISCLOSED.\n\
         // - Contract ids passed in choice arguments range over all active contracts (using one\n\
         //   still needs the visibility above).\n\
         // - `ensure`, `assert` and every other exception reject the transaction. Evaluation\n\
         //   is lazy: a value that would throw but is never used does not reject it.\n\
         // - Parties and Text are str; Int is int. Numeric is a fixed-point int (n means n / SCALE)\n\
         //   with Daml's half-even rounding; nondeterministic Numerics range over NUMS.\n\
         // - Ints are unbounded: Daml's Int64 and Numeric overflow errors are not modelled, so\n\
         //   code that relies on them to reject a transaction can look more permissive here.\n\
         //   ROUND_NUMERIC to more decimals than the type's scale is not rejected either.\n\
         // - Time and Date are ints. `now` (getTime) is any value in TIMES, chosen per transaction.\n\
         // - Records are Quint records, Optional is a set of at most one element, variants and\n\
         //   enums are sum types. Nondeterministic lists have at most {} elements, maps at most 1.",
        opts.source,
        main.name(),
        main.version(),
        main.id,
        ListBounds::new(opts.max_list).values
    );
    if let Some(n) = opts.max_list {
        let _ = writeln!(
            s,
            "// - --max-list {n}: loops over list arguments are unrolled {n} deep, nondeterministic\n\
             //   lists and list domains hold at most {n} elements, and a loop over a list of\n\
             //   unknown length runs at most {n} times with --any-value. Longer lists are left out."
        );
    }
    if multi {
        s.push_str(
            "// - --multi-party: each transaction has a second submitter, `coActor` (possibly the\n\
             //   same party). Both authorize, at least one must see the exercised contract, and\n\
             //   `lastActors` records both.\n",
        );
    }
    if !opts.with.is_empty() {
        let _ = writeln!(
            s,
            "// - Templates from {} take part only as implementers of interfaces the model\n\
             //   uses, and as templates their choices use.",
            opts.with.join(", ")
        );
    }
    if opts.any_value {
        s.push_str(
            "// - Mode --any-value: a value or condition the evaluator cannot compute is any value of\n\
             //   its type from the domains above (PARTIES, AMOUNTS, NUMS, TIMES, any contract id\n\
             //   so far), so a violation that needs a value outside them is still missed. Limits of\n\
             //   the translation (budget, paths, size, code not in the DAR) still drop the choice.\n",
        );
    } else {
        s.push_str(
            "// - Mode default: a choice that needs a value the evaluator cannot compute is left out\n\
             //   of the model (\"Not translated\"); `--any-value` keeps it with an unknown value.\n",
        );
    }
    if !approximated.is_empty() {
        s.push_str(
            "//\n// Approximated (--any-value: values and conditions the evaluator cannot\n\
             // compute are nondeterministic `any…` values):\n",
        );
        for (a, why) in &approximated {
            let _ = writeln!(s, "// - {a}: {}", why.join("; "));
        }
    }
    if !bounded.is_empty() {
        let _ = writeln!(
            s,
            "//\n// Bounded (paths through a symbolic list longer than {}, list arguments\n\
             // longer than {}, and unknown lists longer than {} or maps larger than 1\n\
             // with --any-value, are left out):",
            ListBounds::new(opts.max_list).symbolic,
            ListBounds::new(opts.max_list).values,
            ListBounds::new(opts.max_list).unknown_loops
        );
        for b in &bounded {
            let _ = writeln!(s, "// - {b}");
        }
    }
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
    let nums: Vec<i128> = opts
        .amounts
        .iter()
        .map(|a| {
            parse_numeric(a.trim()).map(|(m, _)| m).ok_or_else(|| {
                format!("--amounts: {a} is not a number with at most {NUM_SCALE} decimals")
            })
        })
        .collect::<Result<_, _>>()?;
    let join = |v: Vec<String>| v.join(", ");
    let _ = writeln!(
        s,
        "  pure val AMOUNTS: Set[int] = Set({})",
        join(
            nums.iter()
                .filter(|m| *m % pow10(NUM_SCALE) == 0)
                .map(|m| (m / pow10(NUM_SCALE)).to_string())
                .collect()
        )
    );
    let _ = writeln!(
        s,
        "  // Numeric (Decimal) values are fixed-point ints: n stands for n / SCALE.\n  \
         pure val SCALE: int = {}\n  \
         pure val NUMS: Set[int] = Set({})",
        pow10(NUM_SCALE),
        join(nums.iter().map(|m| m.to_string()).collect())
    );
    if g.ev.types.borrow().uses_time {
        let _ = writeln!(s, "  pure val TIMES: Set[int] = Set(0, 1, 2)");
    }
    let _ = writeln!(s, "  pure val DISCLOSED: bool = false\n");
    s.push_str(
        "  // n / d rounded half to even (banker's rounding), as Daml rounds Numeric results.\n  \
         pure def roundHalfEven(n: int, d: int): int = {\n    \
         val an = if (n < 0) -n else n\n    \
         val ad = if (d < 0) -d else d\n    \
         val q = an / ad\n    \
         val r = an - q * ad\n    \
         val q2 = if (2 * r > ad or (2 * r == ad and q % 2 == 1)) q + 1 else q\n    \
         if ((n < 0) != (d < 0)) -q2 else q2\n  \
         }\n  \
         // Integer division and remainder rounding towards zero, as in Daml.\n  \
         pure def truncDiv(n: int, d: int): int = {\n    \
         val q = (if (n < 0) -n else n) / (if (d < 0) -d else d)\n    \
         if ((n < 0) != (d < 0)) -q else q\n  \
         }\n  \
         pure def truncMod(n: int, d: int): int = n - d * truncDiv(n, d)\n\n",
    );
    if g.ev.helpers.get() {
        s.push_str(&sort_helpers());
    }
    if !g.ev.key_lts.borrow().is_empty() {
        s.push_str(&map_helpers());
        for (n, (_, lt)) in g.ev.key_lts.borrow().iter() {
            let _ = writeln!(s, "  pure def daKeyLt{n}(a, b) = {lt}");
        }
        s.push('\n');
    }
    // Functions outside the SDK packages (issue #104).
    if !g.ev.pd_text.borrow().is_empty() {
        for d in g.ev.pd_text.borrow().iter() {
            s.push_str(d);
            s.push('\n');
        }
        s.push('\n');
    }
    let templates: Vec<TemplateFields> = g
        .tmpls
        .iter()
        .map(|t| TemplateFields { name: t.name.clone(), fields: field_kinds(g.ev.w, &t.key) })
        .collect();
    let decls = g.ev.types.borrow().declarations();
    if !decls.is_empty() {
        s.push_str("  // Daml variants and enums used by the templates\n");
        s.push_str(&decls);
        s.push('\n');
    }
    for t in &g.tmpls {
        let fs: Vec<String> = t
            .fields
            .iter()
            .map(|(n, q)| format!("{}: {}", fname(n), g.ev.types.borrow().render(q)))
            .collect();
        let _ = writeln!(s, "  // template {}:{}", t.key.1, t.key.2);
        let _ = writeln!(s, "  type {} = {{ {} }}", t.name, fs.join(", "));
    }
    s.push('\n');
    for t in &g.tmpls {
        let _ = writeln!(s, "  var {0}_acs: int -> {0}", t.name);
        let _ = writeln!(s, "  var prev_{0}_acs: int -> {0}", t.name);
    }
    s.push_str("  var nextCid: int\n  var lastActor: str\n");
    if multi {
        s.push_str("  // Every submitter of the last transaction (--multi-party)\n  var lastActors: Set[str]\n");
    }
    s.push_str("  var lastAction: str\n\n");
    let doms = g.doms.borrow();
    if !doms.is_empty() {
        s.push_str("  // Values that nondeterministic arguments range over\n");
        for (i, (_, e)) in doms.iter().enumerate() {
            let _ = writeln!(s, "  val DOM{i} = {e}");
        }
        s.push('\n');
    }
    s.push_str("  action init = all {\n");
    for t in &g.tmpls {
        let _ = writeln!(
            s,
            "    {0}_acs' = Map(),\n    prev_{0}_acs' = Map(),",
            t.name
        );
    }
    s.push_str("    nextCid' = 0,\n    lastActor' = \"\",\n");
    if multi {
        s.push_str("    lastActors' = Set(),\n");
    }
    s.push_str("    lastAction' = \"init\",\n  }\n\n");
    s.push_str(&bodies);
    if actions.is_empty() {
        let mut keep: Vec<String> = Vec::new();
        for t in &g.tmpls {
            keep.push(format!("{0}_acs' = {0}_acs", t.name));
            keep.push(format!("prev_{0}_acs' = {0}_acs", t.name));
        }
        keep.extend(
            [
                "nextCid' = nextCid",
                "lastActor' = lastActor",
                "lastAction' = lastAction",
            ]
            .map(String::from),
        );
        if multi {
            keep.push("lastActors' = lastActors".into());
        }
        let _ = writeln!(
            s,
            "  // Nothing to do: no template or choice could be translated.\n  action step = all {{\n{}\n  }}\n}}",
            keep.iter().map(|a| format!("    {a},")).collect::<Vec<_>>().join("\n")
        );
        let missing = g.missing.take();
        return Ok((
            Output {
                module_name,
                text: s,
                actions,
                skipped,
                translated,
                imported: imported.clone(),
                bounded: bounded.clone(),
                approximated: approximated.clone(),
                templates,
            },
            missing,
        ));
    }
    s.push_str(&str_tables(&s));
    let _ = writeln!(
        s,
        "  action step = any {{\n{}\n  }}\n}}",
        actions
            .iter()
            .map(|a| format!("    {a},"))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let missing = g.missing.take();
    Ok((
        Output {
            module_name,
            text: s,
            actions,
            skipped,
            translated,
            imported,
            bounded,
            approximated,
            templates,
        },
        missing,
    ))
}

#[cfg(test)]
mod tests {
    /// Issue #34: what holds on every way an `ensure` can be `true`.
    #[test]
    fn ensure_holds_keeps_what_every_true_way_checks() {
        let d = |v: V<'static>| Th::done(v);
        let ite = |c: &str, a: V<'static>, b: V<'static>| V::Ite(c.into(), d(a), d(b));
        let force = |t: &Th<'static>| match &*t.0.borrow() {
            TS::Done(v) => v.clone(),
            _ => V::Opaque("not done".into()),
        };
        let holds = |v: &V<'static>, work: u32| {
            ensure_holds(&force, v, &Cell::new(work)).map(|x| x.into_iter().collect::<Vec<_>>())
        };
        // `c && null xs`, with `false` (not an error) on the other ways.
        let v = ite("c", ite("(x.length() == 0)", V::Bool(true), V::Bool(false)), V::Bool(false));
        assert_eq!(holds(&v, 100), Some(vec!["(x.length() == 0)".into(), "c".into()]));
        // Only what both branches check: `case o of None -> null xs; Some _ -> null xs && d`.
        let v = ite(
            "o",
            ite("n", V::Bool(true), V::Fail("e".into())),
            ite("n", ite("d", V::Bool(true), V::Bool(false)), V::Bool(false)),
        );
        assert_eq!(holds(&v, 100), Some(vec!["n".into()]));
        // `null xs || f`: neither holds on every way.
        let v = ite("n", V::Bool(true), ite("f", V::Bool(true), V::Bool(false)));
        assert_eq!(holds(&v, 100), Some(vec![]));
        // A list cut at the bound may be true on longer lists (an `ensure`
        // of `null xs || atLeastFive xs`): it is no error, and claims nothing.
        for cut in [BOUND_CUT, UNROLL_CUT] {
            let v = ite("(x.length() == 0)", V::Bool(true), ite("(x.tail().length() == 0)", V::Bool(false), V::Fail(cut.into())));
            assert_eq!(holds(&v, 100), Some(vec![]), "{cut}");
        }
        // Never true, and a symbolic `true` that claims nothing.
        assert_eq!(holds(&ite("c", V::Bool(false), V::Fail("e".into())), 100), None);
        assert_eq!(holds(&V::Q("b".into()), 100), Some(vec![]));
        // Past the work bound a value claims nothing, and is not taken to
        // be never true: the bound only loses facts.
        let v = ite("c", ite("n", V::Bool(true), V::Bool(false)), V::Bool(false));
        assert_eq!(holds(&v, 5), Some(vec!["c".into(), "n".into()]));
        assert_eq!(holds(&v, 4), Some(vec![]));
        assert_eq!(holds(&v, 0), Some(vec![]));
    }

    #[test]
    fn nil_paths_reads_only_fields_of_the_contract() {
        let conds: std::collections::BTreeSet<String> = [
            "(ensure_this.a.b.length() == 0)",
            "(ensure_this.c.length() == 0)",
            "(ensure_this.length() == 0)",
            "(ensure_this.a.nth(0).length() == 0)",
            "(other.a.length() == 0)",
            "(ensure_this.a.length() > 0)",
            "(ensure_this.a.length() == 0) and (ensure_this.b.length() == 0)",
            "(ensure_thisx.a.length() == 0)",
        ]
        .map(String::from)
        .into();
        assert_eq!(nil_paths(&conds), [".a.b", ".c"]);
    }

    use super::*;

    /// #70: `STR_RANK` ranks the strings themselves, unescaped, in
    /// code-point order: `a"` comes before `a#`, although its escaped form
    /// `a\"` would not, and U+10000 after U+FFFD, although its UTF-16 form
    /// would not. Strings in comments are left out.
    #[test]
    fn str_rank_orders_by_code_point() {
        let texts = ["a#", "a\"", "\u{10000}", "\u{FFFD}", "a\\", "\u{E000}\"", "\u{E001}"];
        let quoted: Vec<String> = texts.iter().map(|t| quote(t)).collect();
        let module = format!("  // a \"zz\" comment\n  val x = Set({})\n", quoted.join(", "));
        let lits: Vec<String> = string_literals(&module).into_iter().collect();
        assert_eq!(lits, ["a\"", "a#", "a\\", "\u{E000}\"", "\u{E001}", "\u{FFFD}", "\u{10000}"]);
        let rank = str_rank(&string_literals(&module));
        let want: Vec<String> = lits.iter().enumerate().map(|(i, t)| format!("{} -> {i}", quote(t))).collect();
        assert!(rank.contains(&format!("Map({})", want.join(", "))), "{rank}");
    }

    /// Issue #77: a retry without the sort helpers that stops only at the
    /// sort, or at a loop over the sorted list, reports the helpers' limit;
    /// any other result of the retry stands.
    #[test]
    fn a_retry_stopped_by_the_sort_names_the_limit() {
        let limit = || Some("more than 64 paths".to_string());
        let sort = || Err::<(), _>(SORT_UNKNOWN.to_string());
        assert_eq!(after_unsorted(limit(), sort()), Err("more than 64 paths".into()));
        let looped = format!("update over a list of unknown length ({SORT_UNKNOWN})");
        assert_eq!(after_unsorted(limit(), Err::<(), _>(looped)), Err("more than 64 paths".into()));
        // #71: the same for a text the retry no longer explodes.
        assert_eq!(after_unsorted(limit(), Err::<(), _>(EXPLODE_UNKNOWN.into())), Err("more than 64 paths".into()));
        assert_eq!(after_unsorted(limit(), Err::<(), _>("builtin X".into())), Err("builtin X".into()));
        assert_eq!(after_unsorted(limit(), Ok(())), Ok(()));
    }

    /// Issue #34: `zip` summarises only the keys and the values of one map,
    /// each call the whole expression, not the start of a longer one.
    #[test]
    fn map_pairs_takes_one_whole_map() {
        let m = "Map().put(x.a, 1).put(\"b)\", 2), daKeyLt0)";
        assert_eq!(
            map_pairs(&format!("daMapKeys({m}"), &format!("daMapValues({m}")).as_deref(),
            Some(format!("daMapPairs({m}").as_str())
        );
        // Another map's values.
        assert_eq!(map_pairs("daMapKeys(m, lt)", "daMapValues(n, lt)"), None);
        // The values first, or keys twice.
        assert_eq!(map_pairs("daMapValues(m, lt)", "daMapKeys(m, lt)"), None);
        assert_eq!(map_pairs("daMapKeys(m, lt)", "daMapKeys(m, lt)"), None);
        // Each call the start of a longer list.
        let (k, v) = ("daMapKeys(m, lt).concat(xs)", "daMapValues(m, lt).concat(xs)");
        assert_eq!(map_pairs(k, v), None);
        assert!(!closes_at_end("m, lt"));
    }

    /// #117: the pieces `STR_SPLIT` gives are strings of the model, so
    /// `STR_RANK` ranks them and `STR_CHARS` lists their code points; a piece
    /// that holds another call's separator is split again (the fixpoint);
    /// a string without the separator has no entry.
    #[test]
    fn split_pieces_are_model_strings() {
        let module = r#"  val a = strSplit("&", x).head()
  val b = strSplit("=", y)
  val c = STR_RANK.get(z) < 0 and STR_CHARS.get(z) == []
  val d = "k=v&j=w"
  val e = "plain"
"#;
        let t = str_tables(module);
        let line = |name: &str| t.lines().find(|l| l.contains(name)).unwrap_or_else(|| panic!("{name}\n{t}")).to_string();
        let split = line("pure val STR_SPLIT");
        assert!(split.contains(r#"("&", "k=v&j=w") -> ["k=v", "j=w"]"#), "{split}");
        assert!(split.contains(r#"("=", "k=v") -> ["k", "v"]"#), "{split}");
        assert!(split.contains(r#"("=", "k=v&j=w") -> ["k", "v&j", "w"]"#), "{split}");
        assert!(!split.contains(r#""plain")"#), "{split}");
        let rank = line("pure val STR_RANK");
        for piece in ["k=v", "j=w", "k", "v", "v&j", "w"] {
            assert!(rank.contains(&format!("{} -> ", quote(piece))), "{piece}\n{rank}");
        }
        let chars = line("pure val STR_CHARS");
        assert!(chars.contains(r#""v&j" -> ["v", "&", "j"]"#), "{chars}");
    }

    /// #117: the pieces are Daml's: the leftmost match each time, without
    /// overlap (`splitOn "aa" "aaa"` is `["", "a"]`), and a separator with a
    /// `"` in it is read back from its quoted literal (`unquote`).
    #[test]
    fn split_matches_leftmost_and_reads_quoted_separators() {
        let q = quote("\"");
        let module = format!("  val a = strSplit(\"aa\", x)\n  val b = strSplit({q}, y)\n  val c = \"aaa\"\n  val d = {}\n", quote("a\"b"));
        let t = str_tables(&module);
        let split = t.lines().find(|l| l.contains("pure val STR_SPLIT")).unwrap_or_else(|| panic!("{t}"));
        assert!(split.contains(r#"("aa", "aaa") -> ["", "a"]"#), "{split}");
        assert!(split.contains(&format!(r#"({q}, {}) -> ["a", "b"]"#, quote("a\"b"))), "{split}");
    }

    /// #73: Quint strings have no escapes, so a quoted text holds no `"`
    /// inside, keeps backslashes as they are, and two texts quote alike
    /// only when they are equal.
    #[test]
    fn quote_is_injective_and_escape_free() {
        let texts = [
            "", "a\"b", "a\\b", "\\", "\"", "\u{E000}", "\u{E000}\u{E001}", "\u{E001}", "\u{E000}\u{E000}", "x\ny", "\\\"",
        ];
        for t in texts {
            let q = quote(t);
            assert!(q.starts_with('"') && q.ends_with('"'), "{q}");
            let body = &q[1..q.len() - 1];
            assert!(!body.contains('"'), "{q}");
            assert_eq!(unquote(body), t, "{q}");
            if !t.contains('"') && !t.contains(QESC) {
                assert_eq!(body, t);
            }
        }
        for a in texts {
            for b in texts {
                assert_eq!(quote(a) == quote(b), a == b, "{a:?} {b:?}");
            }
        }
    }

    /// #58: a list at any depth of an argument's type marks the action
    /// bounded, through every arm of `holds_list`.
    #[test]
    fn a_list_at_any_depth_is_found() {
        let mut ty = Types::default();
        let list = |q: QTy| QTy::List(Box::new(q));
        // data Choice a = None_ | Many a   (a type parameter)
        ty.decls.push(Some(Decl {
            name: "Choice".into(),
            params: vec!["a".into()],
            ctors: vec![("None_".into(), QTy::Unit), ("Many".into(), QTy::Var("a".into()))],
        }));
        // data Bag = Empty | Items [Party]
        ty.decls.push(Some(Decl {
            name: "Bag".into(),
            params: vec![],
            ctors: vec![("Empty".into(), QTy::Unit), ("Items".into(), list(QTy::Str))],
        }));
        let yes = |q: QTy| assert!(holds_list(&ty, &q, 0), "{q:?}");
        let no = |q: QTy| assert!(!holds_list(&ty, &q, 0), "{q:?}");
        yes(list(QTy::Bool));
        yes(QTy::Rec(vec![("x".into(), QTy::Int), ("y".into(), QTy::Rec(vec![("z".into(), list(QTy::Int))]))]));
        yes(QTy::Opt(Box::new(list(QTy::Str))));
        yes(QTy::Map(Box::new(QTy::Str), Box::new(list(QTy::Int))));
        yes(QTy::Map(Box::new(list(QTy::Int)), Box::new(QTy::Int)));
        yes(QTy::Named(1, vec![]));
        yes(QTy::Named(0, vec![list(QTy::Int)]));
        no(QTy::Named(0, vec![QTy::Int]));
        no(QTy::Rec(vec![("x".into(), QTy::Opt(Box::new(QTy::Int))), ("m".into(), QTy::Map(Box::new(QTy::Str), Box::new(QTy::Int)))]));
        no(QTy::Abstract("Val".into()));
        // 16 optionals deep is walked; one more counts as holding a list.
        let nest = |n: usize| (0..n).fold(QTy::Bool, |q, _| QTy::Opt(Box::new(q)));
        no(nest(16));
        yes(nest(17));
    }

    #[test]
    fn numeric_literals_are_fixed_point() {
        assert_eq!(parse_numeric("1.0000000000"), Some((10_000_000_000, 10)));
        assert_eq!(parse_numeric("-0.5"), Some((-5_000_000_000, 1)));
        assert_eq!(parse_numeric("12"), Some((120_000_000_000, 0)));
        assert_eq!(parse_numeric("0.00000000001"), None); // 11 decimals
    }

    #[test]
    fn rounding_is_half_even() {
        // The cases of daml's NumericRounding test, rounded to 2 decimals:
        // 0.055 -> 0.06, 0.025 -> 0.02, 0.016 -> 0.02, 0.011 -> 0.01, and
        // the same with the sign flipped.
        let d = 10;
        for (x, want) in [(55, 6), (25, 2), (16, 2), (11, 1), (10, 1), (15, 2), (5, 0)] {
            assert_eq!(div_half_even(x, d), want, "{x}");
            assert_eq!(div_half_even(-x, d), -want, "-{x}");
            assert_eq!(div_half_even(x, -d), -want, "{x} / -d");
        }
    }

    /// Decimal (scale 10) helpers on fixed-point ints.
    fn dec(s: &str) -> i128 {
        parse_numeric(s).unwrap().0
    }

    #[test]
    fn numeric_builtins_match_daml() {
        // MUL_NUMERIC: 0.5 * 0.5 at scale 10 is exact; at scale 0 it is
        // 0.25 -> 0; 1.5 * 1 at scale 0 -> 2 (half to even); 2.5 -> 2.
        assert_eq!(num_mul(dec("0.5"), dec("0.5"), 10), Some(dec("0.25")));
        assert_eq!(num_mul(dec("0.5"), dec("0.5"), 0), Some(0));
        assert_eq!(num_mul(dec("1.5"), dec("1"), 0), Some(dec("2")));
        assert_eq!(num_mul(dec("2.5"), dec("1"), 0), Some(dec("2")));
        assert_eq!(num_mul(dec("-2.5"), dec("1"), 0), Some(dec("-2")));
        // Beyond i128: left to Quint (unbounded ints).
        assert_eq!(num_mul(dec("1000000000"), dec("10000000000"), 10), None);
        // DIV_NUMERIC: 1 / 3 at scale 10 rounds the last digit down,
        // 2 / 3 up; -1 / 8 at scale 2 is -0.125 -> -0.12 (half to even).
        assert_eq!(num_div(dec("1"), dec("3"), 10), Some(dec("0.3333333333")));
        assert_eq!(num_div(dec("2"), dec("3"), 10), Some(dec("0.6666666667")));
        assert_eq!(num_div(dec("-1"), dec("8"), 2), Some(dec("-0.12")));
        assert_eq!(num_div(dec("5"), dec("2"), 0), Some(dec("2")));
        // CAST_NUMERIC to fewer decimals fails if it loses precision.
        assert_eq!(num_cast(dec("1.5"), 1), Some(dec("1.5")));
        assert_eq!(num_cast(dec("1.25"), 1), None);
        assert_eq!(num_cast(dec("-1.25"), 1), None);
        // ROUND_NUMERIC: the NumericRounding cases at 2 decimals.
        for (x, want) in [
            ("0.055", "0.06"),
            ("0.025", "0.02"),
            ("-0.025", "-0.02"),
            ("-0.055", "-0.06"),
        ] {
            assert_eq!(num_round(dec(x), 2), dec(want), "{x}");
        }
        assert_eq!(num_round(dec("125"), -1), dec("120"));
        assert_eq!(num_round(dec("1.23"), 10), dec("1.23"));
    }

    fn tx(guards: &[&str]) -> Tx {
        Tx::new(guards.iter().map(|g| Step::Guard(g.to_string())).collect())
    }

    fn guards(t: &Tx) -> Vec<&str> {
        t.steps
            .iter()
            .map(|s| match s {
                Step::Guard(g) => g.as_str(),
                Step::Let(v, _) | Step::Nondet(v, _) => v.as_str(),
            })
            .collect()
    }

    /// Issue #27: a fork whose branches add only guards becomes one path
    /// guarded by `if (c) Ga else Gb`. The prefix before the fork stays,
    /// the fork guards `c` and `not(c)` do not.
    #[test]
    fn guard_only_forks_merge_into_one_conditional_guard() {
        let a = tx(&["pre", "c", "ga1", "ga2"]);
        let b = tx(&["pre", "not(c)", "gb"]);
        let ra = [(a, V::Q("va".into()))];
        let rb = [(b, V::Q("vb".into()))];
        let (m, v) = merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).unwrap();
        assert_eq!(guards(&m), ["pre", "(if (c) and { ga1, ga2 } else and { gb })"]);
        // The value is `if c then va else vb`, in that order.
        let side = |t: &Th| match &*t.0.borrow() {
            TS::Done(V::Q(s)) => s.clone(),
            _ => panic!("not a done value"),
        };
        let V::Ite(c, x, y) = v else { panic!("not an Ite") };
        assert_eq!((c.as_str(), side(&x), side(&y)), ("c", "va".into(), "vb".into()));
        // An empty side is `true`; two empty sides leave no guard at all.
        let ra = [(tx(&["pre", "c", "ga"]), V::Unit)];
        let rb = [(tx(&["pre", "not(c)"]), V::Unit)];
        let (m, _) = merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).unwrap();
        assert_eq!(guards(&m), ["pre", "(if (c) and { ga } else true)"]);
        let ra = [(tx(&["pre", "c"]), V::Unit)];
        let rb = [(tx(&["pre", "not(c)"]), V::Unit)];
        let (m, _) = merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).unwrap();
        assert_eq!(guards(&m), ["pre"]);
    }

    /// `Tx::guard` drops a guard that is literally `true`, so a branch's
    /// mark is taken after its own fork guard, not at the fork plus one.
    #[test]
    fn merge_reads_each_branch_from_its_own_mark() {
        let mut a = tx(&["pre"]);
        a.guard("true".into());
        let ma = a.steps.len();
        a.guard("ga".into());
        let mut b = tx(&["pre"]);
        b.guard("not(true)".into());
        let mb = b.steps.len();
        b.guard("gb".into());
        let (m, _) = merge_guard_only("true", 1, (&[(a, V::Unit)], ma), (&[(b, V::Unit)], mb)).unwrap();
        assert_eq!(guards(&m), ["pre", "(if (true) and { ga } else and { gb })"]);
    }

    fn forced<'a>(t: &Th<'a>) -> V<'a> {
        match &*t.0.borrow() {
            TS::Done(v) => v.clone(),
            _ => panic!("not evaluated"),
        }
    }

    fn q(s: &str) -> V<'static> {
        V::Q(s.into())
    }

    fn qtext(v: &V) -> String {
        match v {
            V::Q(s) => s.clone(),
            _ => panic!("not a Quint expression"),
        }
    }

    /// The value of a merged fork (#46): parts that name a branch `val` go
    /// into the tuple `j`, part by part, only where both sides have the
    /// same shape.
    #[test]
    fn join_val_joins_values_of_the_same_shape_only() {
        let locals = vec!["f1".to_string(), "f2".to_string()];
        let join = |a: V<'static>, b: V<'static>| {
            let mut elems = vec![("m1".to_string(), "m2".to_string())];
            let v = join_val(&forced, "c", "j", &a, &b, &locals, &mut elems, 8, &|_| None);
            (v, elems)
        };
        let left = |v| V::Variant(None, "Left".into(), Th::done(v));
        // Same constructor: the argument goes into the tuple, after the map.
        let (v, elems) = join(left(q("f1.x")), left(q("f2.y")));
        match v {
            Some(V::Variant(_, c, a)) => {
                assert_eq!(c, "Left");
                assert_eq!(qtext(&forced(&a)), "j._2");
            }
            _ => panic!("no join"),
        }
        assert_eq!(elems[1], ("f1.x".to_string(), "f2.y".to_string()));
        // Different constructors, or Some against None, do not join.
        let right = V::Variant(None, "Right".into(), Th::done(q("f2.y")));
        assert!(join(left(q("f1.x")), right).0.is_none());
        assert!(join(V::Some_(Th::done(q("f1.x"))), V::None_).0.is_none());
        // Some and a list cell join part by part; a literal joins a Quint
        // expression.
        let (v, elems) = join(V::Some_(Th::done(q("f1.x"))), V::Some_(Th::done(V::Int(0))));
        assert!(matches!(v, Some(V::Some_(_))));
        assert_eq!(elems[1], ("f1.x".to_string(), "0".to_string()));
        let cell = |h, t| V::Cons(Th::done(h), Th::done(t));
        let (v, elems) = join(cell(q("f1.x"), V::Nil), cell(q("f2.y"), V::Nil));
        assert!(matches!(v, Some(V::Cons(..))));
        assert_eq!(elems.len(), 2);
        // A list cell against an empty list does not join.
        assert!(join(cell(q("f1.x"), V::Nil), V::Nil).0.is_none());
        // Records join field by field, only with the same fields.
        let rec = |fs: Vec<(&str, V<'static>)>| {
            V::Rec(Rc::new(fs.into_iter().map(|(n, v)| (n.to_string(), Th::done(v))).collect()))
        };
        let (v, elems) = join(rec(vec![("a", q("f1.a")), ("b", V::Int(1))]), rec(vec![("a", q("f2.a")), ("b", V::Int(2))]));
        assert!(matches!(v, Some(V::Rec(_))));
        assert_eq!(elems.len(), 2, "b names no branch val, so it stays out of j");
        assert!(join(rec(vec![("a", q("f1.a"))]), rec(vec![("z", q("f2.a"))])).0.is_none());
        // Values free of branch vals become `if c then va else vb`.
        let (v, elems) = join(q("nextCid + 0"), V::Int(3));
        assert!(matches!(v, Some(V::Ite(c, ..)) if c == "c"));
        assert_eq!(elems.len(), 1);
    }

    /// Issue #87: a part of any other form than a record is written whole
    /// by `render` in its branch, and joins as one element of `j`.
    #[test]
    fn join_val_writes_parts_of_different_forms_whole() {
        let locals = vec!["f1".to_string(), "f2".to_string()];
        let render = |v: &V<'static>| -> Option<String> {
            Some(match v {
                V::Q(s) => s.clone(),
                V::Num(..) => "NUM".into(),
                V::Nil => "LIST()".into(),
                V::Cons(..) => "LIST(x)".into(),
                V::None_ => "NONE".into(),
                V::Some_(_) => "SOME".into(),
                V::Variant(_, c, _) => format!("VAR({c})"),
                V::Ite(..) => "ITE".into(),
                V::Rec(_) => panic!("a record is never written whole"),
                _ => return None,
            })
        };
        let join = |a: V<'static>, b: V<'static>| {
            let mut elems = vec![("m1".to_string(), "m2".to_string())];
            let v = join_val(&forced, "c", "j", &a, &b, &locals, &mut elems, 8, &render);
            (v, elems)
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let num = || V::Num(0, 10);
        let ite = || V::Ite("f2.ok".into(), Th::done(q("f2.a")), Th::done(V::Int(0)));
        let cell = |h| V::Cons(Th::done(h), Th::done(V::Nil));
        let some = |v| V::Some_(Th::done(v));
        for (a, b, want) in [
            (num(), q("f2.a"), pair("NUM", "f2.a")),
            (num(), ite(), pair("NUM", "ITE")),
            (V::Nil, cell(q("f2.a")), pair("LIST()", "LIST(x)")),
            (V::None_, some(q("f2.a")), pair("NONE", "SOME")),
            (
                V::Variant(None, "Left".into(), Th::done(q("f1.a"))),
                V::Variant(None, "Right".into(), Th::done(V::Int(1))),
                pair("VAR(Left)", "VAR(Right)"),
            ),
        ] {
            let (v, elems) = join(a, b);
            assert_eq!(v.map(|v| qtext(&v)), Some("j._2".to_string()));
            assert_eq!(elems[1], want);
        }
        // Records still join field by field, so a record against any other
        // form, or two records with other fields, do not join.
        let rec = |n: &str| V::Rec(Rc::new(vec![(n.to_string(), Th::done(q("f1.a")))]));
        assert!(join(rec("a"), ite()).0.is_none());
        assert!(join(rec("a"), rec("z")).0.is_none());
        let (v, elems) = join(rec("a"), V::Rec(Rc::new(vec![("a".into(), Th::done(num()))])));
        assert!(matches!(v, Some(V::Rec(_))));
        assert_eq!(elems[1], pair("f1.a", "NUM"));
        // A part `render` cannot write leaves the fork unmerged.
        let (v, _) = join(num(), V::Opaque("unknown".into()));
        assert!(v.is_none());
    }

    /// A conditional value whose condition reads a branch `val` names it.
    #[test]
    fn local_free_looks_into_conditions() {
        let locals = vec!["f1".to_string()];
        let ite = |c: &str| V::Ite(c.into(), Th::done(V::Int(1)), Th::done(V::Int(2)));
        assert!(!local_free(&forced, &ite("(f1.tag > 0)"), &locals, 8));
        assert!(local_free(&forced, &ite("(f12.tag > 0)"), &locals, 8));
        assert!(!local_free(&forced, &ite("c"), &locals, 0), "out of depth counts as naming");
    }

    #[test]
    fn is_ok_val_matches_ok_and_digits_only() {
        assert!(is_ok_val("ok12"));
        assert!(!is_ok_val("ok"));
        assert!(!is_ok_val("ok_12"));
        assert!(!is_ok_val("okay1"));
        assert!(!is_ok_val("j12"));
    }

    #[test]
    fn names_matches_whole_words_only() {
        assert!(names("f12.tag", "f12"));
        assert!(names("(f12)", "f12"));
        assert!(names("f12", "f12"));
        assert!(!names("f123.tag", "f12"));
        assert!(!names("xf12", "f12"));
        assert!(!names("a_f12", "f12"));
        assert!(names("f1 + f12", "f12"));
    }

    /// A merged branch (#46): guards gate the rest, `val`s open a block.
    #[test]
    fn render_branch_gates_vals_behind_guards() {
        let steps = vec![
            Step::Guard("m.keys().contains(k)".into()),
            Step::Let("x".into(), "m.get(k)".into()),
            Step::Guard("x > 0".into()),
            Step::Guard("y".into()),
            Step::Let("n".into(), "m.put(k, x)".into()),
        ];
        assert_eq!(
            render_branch(&steps, "(n, x)", "F"),
            "(if (m.keys().contains(k)) { val x = m.get(k) (if (and { x > 0, y }) { val n = m.put(k, x) (n, x) } else F) } else F)"
        );
        assert_eq!(render_branch(&[], "L", "F"), "L");
    }

    /// #57: a loop step's paths fold only where they part at `c` and
    /// `not(c)`, or at recorded dispatch guards on one contract id; any
    /// other split is refused, so the loop is unrolled.
    #[test]
    fn loop_steps_fold_only_at_exclusive_splits() {
        let g = |xs: &[&str]| xs.iter().map(|x| Step::Guard(x.to_string())).collect::<Vec<_>>();
        let n = std::cell::Cell::new(0);
        let fresh = |b: &str| {
            n.set(n.get() + 1);
            format!("{b}{}", n.get())
        };
        let none = HashMap::new();
        let (a, b, c) = (g(&["p", "c", "x"]), g(&["p", "not(c)"]), g(&["p", "q"]));
        let tree = loop_tree(&[(&a, "A"), (&b, "B")], "F", &none, &fresh).unwrap();
        assert_eq!(
            tree,
            "(if (p) { val b1 = (if (and { c, x }) A else F) val b2 = (if (not(c)) B else F) if (b1.ok) b1 else b2 } else F)"
        );
        // Two guards that are not each other's negation may both hold.
        assert!(loop_tree(&[(&a, "A"), (&c, "C")], "F", &none, &fresh).is_none());
        // Recorded dispatch guards on one contract id chain; on two ids, or
        // unrecorded, they are refused.
        let (t, u) = (g(&["T.keys().contains(i)"]), g(&["U.keys().contains(i)"]));
        let mut d = HashMap::new();
        d.insert("T.keys().contains(i)".to_string(), "i".to_string());
        d.insert("U.keys().contains(i)".to_string(), "i".to_string());
        let tree = loop_tree(&[(&t, "A"), (&u, "B")], "F", &d, &fresh).unwrap();
        assert!(tree.ends_with("if (b3.ok) b3 else b4 }"), "{tree}");
        d.insert("U.keys().contains(i)".to_string(), "j".to_string());
        assert!(loop_tree(&[(&t, "A"), (&u, "B")], "F", &d, &fresh).is_none());
        assert!(loop_tree(&[(&t, "A"), (&u, "B")], "F", &none, &fresh).is_none());
    }

    /// No guard-only merge when a branch has a `val` (a fetch, create or
    /// archive) or more than one path.
    #[test]
    fn forks_with_effects_or_several_paths_do_not_merge() {
        let mut a = tx(&["pre", "c"]);
        a.steps.push(Step::Let("x".into(), "m.get(k)".into()));
        let ra = [(a, V::Unit)];
        let rb = [(tx(&["pre", "not(c)"]), V::Unit)];
        assert!(merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).is_none());
        // A `nondet` (--any-value) is not a guard either.
        let mut a = tx(&["pre", "c"]);
        a.steps.push(Step::Nondet("any1".into(), "PARTIES".into()));
        let ra = [(a, V::Unit)];
        assert!(merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).is_none());
        // Nor when the branches disagree on the contract maps, the creates or
        // the contracts seen, although they added only guards.
        let mut a = tx(&["pre", "c"]);
        a.maps.insert(0, "T_1".into());
        let ra = [(a, V::Unit)];
        assert!(merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).is_none());
        let mut a = tx(&["pre", "c"]);
        a.created = 1;
        let ra = [(a, V::Unit)];
        assert!(merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).is_none());
        let mut a = tx(&["pre", "c"]);
        a.seen.push("cid".into());
        let ra = [(a, V::Unit)];
        assert!(merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).is_none());
        let ra = [(tx(&["pre", "c", "g1"]), V::Unit), (tx(&["pre", "c", "g2"]), V::Unit)];
        assert!(merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).is_none());
        let rb: [(Tx, V); 0] = [];
        let ra = [(tx(&["pre", "c"]), V::Unit)];
        assert!(merge_guard_only("c", 1, (&ra, 2), (&rb, 2)).is_none());
    }

    /// #74: Daml's key order for the key types the maporder fixture has no
    /// map of: booleans, a record led by an int whose ints tie, a variant
    /// mixing constructors with and without an argument, a generic variant,
    /// a nested optional, negative ints. Each list is ascending in Daml's
    /// order (Ordering.scala, digital-asset/canton); Quint checks `<` on
    /// every pair. Without QUINT only the refusals are checked.
    #[test]
    fn key_order_matches_daml() {
        let mut ty = Types::default();
        // data Mixed = A | B Int | C
        ty.decls.push(Some(Decl {
            name: "Mixed".into(),
            params: vec![],
            ctors: vec![("A".into(), QTy::Unit), ("B".into(), QTy::Int), ("C".into(), QTy::Unit)],
        }));
        // data Either a b = Left a | Right b
        ty.decls.push(Some(Decl {
            name: "Either".into(),
            params: vec!["t_a".into(), "t_b".into()],
            ctors: vec![("Left".into(), QTy::Var("t_a".into())), ("Right".into(), QTy::Var("t_b".into()))],
        }));
        let n = std::cell::Cell::new(0);
        let fresh = |b: &str| {
            n.set(n.get() + 1);
            format!("{b}_{}", n.get())
        };
        let lt = |t: &QTy| key_lt(&ty, &fresh, t, "a", "b", 0);
        let opt = |q: QTy| QTy::Opt(Box::new(q));
        // The refusals name the key type.
        for (t, why) in [
            (QTy::Cid(None), "contract ids"),
            (QTy::List(Box::new(QTy::Int)), "list keys"),
            (QTy::Map(Box::new(QTy::Str), Box::new(QTy::Int)), "map keys"),
            (QTy::Var("t_k".into()), "generic"),
            (QTy::Abstract("AnyValue".into()), "recursive type AnyValue"),
            ((0..14).fold(QTy::Int, |q, _| opt(q)), "nested too deeply"),
            (QTy::Rec(vec![("x".into(), QTy::Int), ("c".into(), QTy::Cid(None))]), "contract ids"),
        ] {
            let e = lt(&t).unwrap_err();
            assert!(e.contains(why), "{t:?}: {e}");
        }
        let cases: Vec<(QTy, &str)> = vec![
            (QTy::Bool, "[false, true]"),
            (QTy::Int, "[-5, 0, 3]"),
            (QTy::Unit, "[()]"),
            (
                QTy::Rec(vec![("n".into(), QTy::Int), ("p".into(), QTy::Str)]),
                r#"[{ n: 0, p: "bob" }, { n: 1, p: "alice" }, { n: 1, p: "bob" }, { n: 2, p: "alice" }]"#,
            ),
            (QTy::Named(0, vec![]), "[Mixed_A, Mixed_B(0), Mixed_B(5), Mixed_C]"),
            (
                QTy::Named(1, vec![QTy::Str, QTy::Int]),
                r#"[Either_Left("alice"), Either_Left("bob"), Either_Right(0), Either_Right(3)]"#,
            ),
            (opt(opt(QTy::Int)), "[Set(), Set(Set()), Set(Set(0)), Set(Set(1))]"),
        ];
        let mut module = String::from("module keyorder {\n  pure val STR_RANK: str -> int = Map(\"alice\" -> 0, \"bob\" -> 1)\n");
        module.push_str(&ty.declarations());
        let mut checks = Vec::new();
        for (i, (t, xs)) in cases.iter().enumerate() {
            let q = lt(t).unwrap();
            let _ = writeln!(module, "  pure def lt{i}(a, b) = {q}\n  pure val xs{i} = {xs}");
            checks.push(format!(
                "xs{i}.indices().forall(i => xs{i}.indices().forall(j => lt{i}(xs{i}[i], xs{i}[j]) == (i < j)))"
            ));
        }
        let _ = writeln!(
            module,
            "  var x: int\n  action init = x' = 0\n  action step = x' = x\n  val ok = and {{\n    {}\n  }}\n}}",
            checks.join(",\n    ")
        );
        let Ok(quint) = std::env::var("QUINT") else {
            eprintln!("QUINT not set; skipping");
            return;
        };
        let quint: Vec<&str> = quint.split_whitespace().collect();
        let dir = std::env::temp_dir().join(format!("keyorder-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keyorder.qnt"), &module).unwrap();
        let out = std::process::Command::new(quint[0])
            .args(&quint[1..])
            .current_dir(&dir)
            .args(["run", "keyorder.qnt", "--invariant=ok", "--max-steps=1", "--max-samples=1", "--backend=typescript"])
            .output()
            .unwrap();
        let r = String::from_utf8_lossy(&out.stdout);
        assert!(r.contains("[ok] No violation found"), "{module}\n{r}{}", String::from_utf8_lossy(&out.stderr));
    }
}
