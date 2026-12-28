set_option linter.unusedVariables false
set_option autoImplicit false
set_option maxRecDepth 4096
noncomputable section

/-! Fixed library: Daml-LF builtins and the ledger, written once. -/
namespace LF
abbrev Numeric (_n : Nat) := Int
abbrev ContractId (_t : Type) := Nat
abbrev Party := String
abbrev Date := Int
abbrev Timestamp := Int
abbrev Arrow (a b : Type) := a → b
structure Any where opaque_val : Nat
  deriving Inhabited
structure TypeRep where opaque_val : Nat
  deriving Inhabited
structure AnyException where opaque_val : Nat
  deriving Inhabited
structure UnknownType where opaque_val : Nat
  deriving Inhabited
abbrev FAILURE_CATEGORY := Nat
abbrev GenMap (k v : Type) := List (k × v)
abbrev TextMap (v : Type) := List (String × v)
inductive RoundingMode where
  | up | down | ceiling | floor | halfUp | halfDown | halfEven | unnecessary
  deriving Inhabited
def RoundingMode.ofNat : Nat → RoundingMode
  | 0 => .up | 1 => .down | 2 => .ceiling | 3 => .floor | 4 => .halfUp | 5 => .halfDown | 6 => .halfEven | _ => .unnecessary

universe u v
/-- `error` and `throw` at a type, with their message. An update fails; any other type
gets an opaque value that depends on the message, so a proof holds for whatever it is. -/
class Abort (α : Type u) where
  abort : α
  abortMsg : String → α
/-- An opaque value of `α` for each message; `w` only shows that `α` has a value. -/
opaque hideMsg {α : Type u} (w : α) (msg : String) : α := w
/-- The `Abort` instance of a type with a value `w`: opaque, so nothing is known of it. -/
@[reducible] def Abort.hiding {α : Type u} (w : α) : Abort α := { abort := hideMsg w "abort", abortMsg := hideMsg w }
instance (priority := low) instAbortInh {α : Type u} [Inhabited α] : Abort α := Abort.hiding default
instance instInhAbort {α : Type u} [Abort α] : Inhabited α := ⟨Abort.abort⟩
instance {α : Type u} {β : Type v} [Abort β] : Abort (α → β) :=
  { abort := fun _ => Abort.abort, abortMsg := fun m _ => Abort.abortMsg m }
/-- A polymorphic method's type, `(a : Type) → [Abort a] → X a`. -/
instance {X : (a : Type) → Abort a → Sort v} [h : ∀ (a : Type) [i : Abort a], Inhabited (X a i)] :
    Inhabited ((a : Type) → [i : Abort a] → X a i) := ⟨fun a _ => (h a).default⟩
/-- A construct the translation does not support: an opaque function of the construct's
free variables `args`. Opaque, so a proof holds for every value it could stand for: at an
update type, for every effect on the ledger. -/
opaque unsupported {α : Sort u} [Inhabited α] {β : Sort v} (what : String) (args : β) : α

structure Ledger (C : Type) where
  nextCid : Nat
  acs : List (Nat × C)

def Update (C : Type) (α : Type) := Ledger C → Except String (α × Ledger C)

variable {C : Type}
def upure {α : Type} (a : α) : Update C α := fun l => .ok (a, l)
def ubind {α β : Type} (m : Update C α) (k : α → Update C β) : Update C β := fun l =>
  match m l with
  | .ok (a, l') => k a l'
  | .error e => .error e
def ufail {α : Type} (msg : String) : Update C α := fun _ => .error msg
def uarchive (cid : Nat) : Update C Unit := fun l =>
  .ok ((), { l with acs := l.acs.eraseP (fun p => p.1 == cid) })
def ucreate {T : Type} (pre : T → Bool) (inj : T → C) (c : T) : Update C Nat := fun l =>
  if pre c then .ok (l.nextCid, { nextCid := l.nextCid + 1, acs := l.acs ++ [(l.nextCid, inj c)] })
  else .error "precondition"
def ulookup {T : Type} (cid : ContractId T) : Update C (Option C) := fun l => .ok (l.acs.lookup cid, l)
instance {α : Type} : Abort (Update C α) := { abort := ufail "abort", abortMsg := ufail }
@[simp] theorem upure_apply {α : Type} (a : α) (l : Ledger C) : upure a l = .ok (a, l) := rfl
@[simp] theorem ufail_apply {α : Type} (m : String) (l : Ledger C) : (ufail m : Update C α) l = .error m := rfl
@[simp] theorem ubind_upure {α β : Type} (a : α) (k : α → Update C β) : ubind (upure a) k = k a := rfl
@[simp] theorem abort_update {α : Type} : (Abort.abort : Update C α) = ufail "abort" := rfl
@[simp] theorem cond_apply {α β : Type} (b : Bool) (f g : α → β) (x : α) : (bif b then f else g) x = bif b then f x else g x := by
  cases b <;> rfl
@[simp] theorem ite_apply' {α β : Type} (c : Prop) [Decidable c] (f g : α → β) (x : α) :
    (if c then f else g) x = if c then f x else g x := by
  by_cases h : c <;> simp [h]
@[simp] theorem ite_update {α : Type} (c : Prop) [Decidable c] (f g : Update C α) (l : Ledger C) :
    (if c then f else g) l = if c then f l else g l := by
  by_cases h : c <;> simp [h]
@[simp] theorem cond_update {α : Type} (b : Bool) (f g : Update C α) (l : Ledger C) :
    (bif b then f else g) l = bif b then f l else g l := by
  cases b <;> rfl
/-- The ledger time a transaction sees: unknown, but reading it neither fails nor changes
the ledger. -/
opaque timeOf : Ledger C → Timestamp
def ugetTime : Update C Timestamp := fun l => .ok (timeOf l, l)

@[simp] theorem ubind_ok {α β : Type} (m : Update C α) (k : α → Update C β) (l l' : Ledger C) (r : β) :
    ubind m k l = .ok (r, l') ↔ ∃ a l1, m l = .ok (a, l1) ∧ k a l1 = .ok (r, l') := by
  unfold ubind; constructor
  · intro h; split at h
    · exact ⟨_, _, by assumption, h⟩
    · simp at h
  · rintro ⟨a, l1, h1, h2⟩; simp [h1, h2]
@[simp] theorem upure_ok {α : Type} (a r : α) (l l' : Ledger C) : upure a l = .ok (r, l') ↔ r = a ∧ l' = l := by
  simp [upure]; constructor <;> (intro h; obtain ⟨_, _⟩ := h; subst_vars; simp)
@[simp] theorem ufail_ok {α : Type} (m : String) (l l' : Ledger C) (r : α) : ufail m l = .ok (r, l') ↔ False := by
  simp [ufail]
@[simp] theorem uarchive_ok (cid : Nat) (l l' : Ledger C) (r : Unit) :
    uarchive cid l = .ok (r, l') ↔ l' = { l with acs := l.acs.eraseP (fun p => p.1 == cid) } := by
  simp [uarchive, eq_comm]
@[simp] theorem ucreate_ok {T : Type} (pre : T → Bool) (inj : T → C) (c : T) (l l' : Ledger C) (r : Nat) :
    ucreate pre inj c l = .ok (r, l') ↔
      pre c = true ∧ r = l.nextCid ∧ l' = { nextCid := l.nextCid + 1, acs := l.acs ++ [(l.nextCid, inj c)] } := by
  unfold ucreate
  by_cases h : pre c = true
  · simp only [h, ite_true, Except.ok.injEq, Prod.mk.injEq, true_and]
    constructor
    · rintro ⟨rfl, rfl⟩; exact ⟨rfl, rfl⟩
    · rintro ⟨rfl, rfl⟩; exact ⟨rfl, rfl⟩
  · simp [h]
@[simp] theorem ulookup_ok {T : Type} (cid : ContractId T) (l l' : Ledger C) (r : Option C) :
    ulookup cid l = .ok (r, l') ↔ r = l.acs.lookup cid ∧ l' = l := by
  simp [ulookup]; constructor <;> (intro h; obtain ⟨_, _⟩ := h; subst_vars; simp)

theorem sum_eraseP_lookup (f : C → Int) (acs : List (Nat × C)) (cid : Nat) (c : C)
    (h : acs.lookup cid = some c) :
    ((acs.eraseP (fun p => p.1 == cid)).map (fun p => f p.2)).sum = (acs.map (fun p => f p.2)).sum - f c := by
  induction acs with
  | nil => simp at h
  | cons p t ih =>
    obtain ⟨k, v⟩ := p
    by_cases hk : cid = k
    · subst hk; simp [List.lookup] at h; subst h; simp [List.eraseP]; omega
    · have hk' : (k == cid) = false := by simp; omega
      simp [List.lookup, show (cid == k) = false by simp; omega] at h
      simp [List.eraseP, hk', ih h]; omega

/-! Builtin functions. Each takes its LF type arguments explicitly. -/
def ADD_NUMERIC (_n : Nat) (a b : Int) : Int := a + b
def SUB_NUMERIC (_n : Nat) (a b : Int) : Int := a - b
def ADD_INT64 (a b : Int) : Int := a + b
def SUB_INT64 (a b : Int) : Int := a - b
def MUL_INT64 (a b : Int) : Int := a * b
def EQUAL (α : Type) [BEq α] (a b : α) : Bool := a == b
def LESS (α : Type) [LT α] [DecidableRel (α := α) (· < ·)] (a b : α) : Bool := decide (a < b)
def LESS_EQ (α : Type) [LE α] [DecidableRel (α := α) (· ≤ ·)] (a b : α) : Bool := decide (a ≤ b)
def GREATER (α : Type) [LT α] [DecidableRel (α := α) (· < ·)] (a b : α) : Bool := decide (b < a)
def GREATER_EQ (α : Type) [LE α] [DecidableRel (α := α) (· ≤ ·)] (a b : α) : Bool := decide (b ≤ a)
/-- An order on a type that holds contract ids: Daml orders ids by their bytes, which are
unknown here, so each comparison is opaque. -/
opaque LESS_OPAQUE (α : Type) (a b : α) : Bool
opaque LESS_EQ_OPAQUE (α : Type) (a b : α) : Bool
opaque GREATER_OPAQUE (α : Type) (a b : α) : Bool
opaque GREATER_EQ_OPAQUE (α : Type) (a b : α) : Bool
def FOLDR (a b : Type) (f : a → b → b) (z : b) (xs : List a) : b := xs.foldr f z
def FOLDL (a b : Type) (f : b → a → b) (z : b) (xs : List a) : b := xs.foldl f z
def DIV_INT64 (a b : Int) : Int := a.tdiv b
def MOD_INT64 (a b : Int) : Int := a.tmod b
opaque MUL_NUMERIC (n1 n2 n3 : Nat) (s : Int) (a b : Int) : Int
opaque DIV_NUMERIC (n1 n2 n3 : Nat) (s : Int) (a b : Int) : Int
def APPEND_TEXT (a b : String) : String := a ++ b
def ERROR (α : Type) [Abort α] (msg : String) : α := Abort.abortMsg msg
opaque INT64_TO_TEXT (i : Int) : String
opaque NUMERIC_TO_TEXT (_n : Nat) (i : Int) : String
opaque PARTY_TO_TEXT (p : String) : String
def TRACE (α : Type) (_msg : String) (a : α) : α := a
def EQUAL_LIST (α : Type) (eq : α → α → Bool) : List α → List α → Bool
  | [], [] => true
  | x :: xs, y :: ys => eq x y && EQUAL_LIST α eq xs ys
  | _, _ => false
opaque EXP_INT64 (a b : Int) : Int
opaque ROUND_NUMERIC (n : Nat) (d : Int) (x : Int) : Int
opaque CAST_NUMERIC (n1 n2 : Nat) (s : Int) (x : Int) : Int
opaque SHIFT_NUMERIC (n1 n2 : Nat) (s : Int) (x : Int) : Int
def INT64_TO_NUMERIC (n : Nat) (_s : Int) (i : Int) : Int := i * 10 ^ n
def NUMERIC_TO_INT64 (n : Nat) (x : Int) : Int := x.tdiv (10 ^ n)
def DATE_TO_UNIX_DAYS (d : Int) : Int := d
def UNIX_DAYS_TO_DATE (d : Int) : Int := d
def TIMESTAMP_TO_UNIX_MICROSECONDS (t : Int) : Int := t
def UNIX_MICROSECONDS_TO_TIMESTAMP (t : Int) : Int := t
opaque TIMESTAMP_TO_TEXT (t : Int) : String
opaque DATE_TO_TEXT (d : Int) : String
opaque TEXT_TO_PARTY (t : String) : Option String
opaque TEXT_TO_INT64 (t : String) : Option Int
opaque TEXT_TO_NUMERIC (n : Nat) (s : Int) (t : String) : Option Int
opaque CONTRACT_ID_TO_TEXT (α : Type) (c : Nat) : Option String
def COERCE_CONTRACT_ID (α β : Type) (c : Nat) : Nat := c
opaque SHA256_TEXT (t : String) : String
opaque SHA256_HEX (t : String) : String
opaque KECCAK256_TEXT (t : String) : String
def EXPLODE_TEXT (t : String) : List String := t.toList.map Char.toString
def IMPLODE_TEXT (ts : List String) : String := String.join ts
def TEXT_TO_CODE_POINTS (t : String) : List Int := t.toList.map (fun c => (c.toNat : Int))
opaque CODE_POINTS_TO_TEXT (cs : List Int) : String
opaque ANY_EXCEPTION_MESSAGE (e : AnyException) : String
/-! A `TextMap` is a list of entries sorted by key, as in Daml-LF. -/
def TEXTMAP_EMPTY (α : Type) : TextMap α := []
def TEXTMAP_INSERT (α : Type) (k : String) (v : α) : TextMap α → TextMap α
  | [] => [(k, v)]
  | (k', v') :: r => if k == k' then (k, v) :: r else if k < k' then (k, v) :: (k', v') :: r
    else (k', v') :: TEXTMAP_INSERT α k v r
def TEXTMAP_LOOKUP (α : Type) (k : String) (m : TextMap α) : Option α := m.lookup k
def TEXTMAP_DELETE (α : Type) (k : String) (m : TextMap α) : TextMap α := m.filter (fun p => p.1 != k)
def TEXTMAP_SIZE (α : Type) (m : TextMap α) : Int := m.length
/-- The struct type `⟨key : Text, value : α⟩` (fields in order of their names, as the
translator writes every struct type that no synonym names). -/
structure «struct:key,value» (t0 : Type) [Abort t0] (t1 : Type) [Abort t1] where
  key : t0 := Abort.abort
  value : t1 := Abort.abort
instance {t0 : Type} [Abort t0] {t1 : Type} [Abort t1] : Abort («struct:key,value» t0 t1) := Abort.hiding {}
def TEXTMAP_TO_LIST (α : Type) [Abort α] (m : TextMap α) : List («struct:key,value» String α) :=
  m.map (fun p => { key := p.1, value := p.2 })
/-! A `GenMap` keeps its entries in Daml-LF's order of the keys, which the prelude does not
model: every operation but the empty map is opaque. -/
def GENMAP_EMPTY (α β : Type) : GenMap α β := []
opaque GENMAP_INSERT (α β : Type) (k : α) (v : β) (m : GenMap α β) : GenMap α β
opaque GENMAP_LOOKUP (α β : Type) (k : α) (m : GenMap α β) : Option β
opaque GENMAP_DELETE (α β : Type) (k : α) (m : GenMap α β) : GenMap α β
opaque GENMAP_KEYS (α β : Type) (m : GenMap α β) : List α
opaque GENMAP_VALUES (α β : Type) (m : GenMap α β) : List β
opaque GENMAP_SIZE (α β : Type) (m : GenMap α β) : Int
end LF

