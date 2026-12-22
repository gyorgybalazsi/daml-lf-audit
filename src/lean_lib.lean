/-! Library for the theorems that `lfaudit lean` writes (#125): sums over the
contracts of a map, written by `lfaudit`, not by hand. `supply`-style folds over
a set of contract ids add one term per id, so they are sums whatever order the
set is stored in; creating a contract under a fresh id adds its term, and
archiving one takes its term away. -/

namespace LfauditSums

/-- The sum of `g` over a list. -/
def wsum (l : List Int) (g : Int → Int) : Int := l.foldl (fun acc k => acc + g k) 0

theorem foldl_add (l : List Int) (g : Int → Int) (c : Int) :
    l.foldl (fun acc k => acc + g k) c = c + l.foldl (fun acc k => acc + g k) 0 := by
  induction l generalizing c with
  | nil => simp
  | cons x l ih =>
    simp only [List.foldl_cons]
    rw [ih (c + g x), ih (0 + g x)]
    omega

theorem wsum_cons (x : Int) (l : List Int) (g : Int → Int) : wsum (x :: l) g = g x + wsum l g := by
  simp only [wsum, List.foldl_cons]
  rw [foldl_add]
  omega

theorem wsum_perm {l₁ l₂ : List Int} (p : l₁.Perm l₂) (g : Int → Int) : wsum l₁ g = wsum l₂ g :=
  p.foldl_eq' (fun _ _ _ _ _ => by omega) 0

theorem wsum_congr {l : List Int} {g g' : Int → Int} (h : ∀ x ∈ l, g x = g' x) : wsum l g = wsum l g' := by
  induction l with
  | nil => rfl
  | cons x l ih =>
    rw [wsum_cons, wsum_cons, h x List.mem_cons_self, ih (fun y hy => h y (List.mem_cons_of_mem x hy))]

/-- The sum of `g` over a set. -/
def ssum (s : Quint.Set Int) (g : Int → Int) : Int := wsum (Quint.Set.toList s) g

theorem nodup_toList (s : Quint.Set Int) : (Quint.Set.toList s).Nodup :=
  (Std.ExtTreeSet.distinct_toList (t := s)).imp fun h heq => h (Std.LawfulEqCmp.compare_eq_iff_eq.mpr heq)

theorem fold_add (s : Quint.Set Int) (f : Int → Int → Int) (g : Int → Int) (hf : ∀ acc k, f acc k = acc + g k) :
    Quint.Set.fold s 0 f = ssum s g := by
  have : f = fun acc k => acc + g k := funext fun acc => funext fun k => hf acc k
  subst this
  rfl

theorem ssum_ext {s t : Quint.Set Int} (h : ∀ x, x ∈ s ↔ x ∈ t) (g : Int → Int) : ssum s g = ssum t g := by
  rw [Std.ExtTreeSet.ext_mem h]

theorem ssum_congr {s : Quint.Set Int} {g g' : Int → Int} (h : ∀ x ∈ s, g x = g' x) : ssum s g = ssum s g' :=
  wsum_congr fun x hx => h x ((Quint.Set.mem_toList x s).mp hx)

/-- A set that is `t` with one more element `k`. -/
theorem ssum_insert {s t : Quint.Set Int} {k : Int} (h : ∀ x, x ∈ s ↔ x = k ∨ x ∈ t) (hk : k ∉ t)
    (g : Int → Int) : ssum s g = g k + ssum t g := by
  have hp : (Quint.Set.toList s).Perm (k :: Quint.Set.toList t) := by
    refine (List.perm_ext_iff_of_nodup (nodup_toList s)
      (List.nodup_cons.mpr ⟨by simpa using hk, nodup_toList t⟩)).mpr fun a => ?_
    simp [h]
  unfold ssum
  rw [wsum_perm hp, wsum_cons]

end LfauditSums


namespace Lfaudit
open LfauditSums

variable {T : Type} [Inhabited T]

/-- The sum of `w` over the contracts of a map. -/
def S (m : Quint.Map Int T) (w : T → Int) : Int := ssum (Quint.Map.keys m) (fun k => w (Quint.Map.get m k))

theorem S_put {m : Quint.Map Int T} {k : Int} (v : T) (hk : k ∉ m) (w : T → Int) :
    S (Quint.Map.put m k v) w = w v + S m w := by
  unfold S
  rw [ssum_insert (t := Quint.Map.keys m) (k := k) (fun x => by simp) (by simpa using hk)]
  rw [Quint.Map.get_put_self]
  congr 1
  exact ssum_congr fun x hx => by
    have : k ≠ x := fun he => hk (he ▸ (Quint.Map.mem_keys x m).mp hx)
    rw [Quint.Map.get_put_of_ne _ this]

abbrev erase (m : Quint.Map Int T) (x : Int) : Quint.Map Int T :=
  Quint.Map.mapBy ((Quint.Map.keys m).exclude (Quint.Set.ofList [x])) fun k => Quint.Map.get m k

theorem mem_erase {m : Quint.Map Int T} {x y : Int} : y ∈ erase m x ↔ y ∈ m ∧ y ≠ x := by
  simp [erase]

theorem S_erase {m : Quint.Map Int T} {x : Int} (hx : x ∈ m) (w : T → Int) :
    S m w = w (Quint.Map.get m x) + S (erase m x) w := by
  unfold S
  rw [ssum_insert (t := Quint.Map.keys (erase m x)) (k := x)
    (fun y => by simp only [Quint.Map.mem_keys, mem_erase]; by_cases hy : y = x <;> simp_all)
    (by simp)]
  congr 1
  exact ssum_congr fun y hy => by
    simp only [erase]
    rw [Quint.Map.get_mapBy]
    simpa [mem_erase] using hy

end Lfaudit
