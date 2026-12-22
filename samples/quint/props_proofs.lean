import Quint

/-! `safeIou` of `props.qnt` (no mint and no theft for `Iou`) proved for every reachable state of the
model that `lfaudit quint` generates from the sample DAR, over the steps that `#gen_steps` states.
No SMT solver is called. Checked by:

    quint verify props.qnt --backend veil --main props --proofs props_proofs.lean --invariants safeIou
-/

/-! ## Sums over a set of contract ids

`supply` and `heldFrom` fold over the keys of a map. The fold adds one term per key, so it is a sum,
whatever order the set is stored in. -/

namespace IouSums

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

end IouSums

quint_module "props.qnt" (main := props) (declared := false) (invariants := [safeIou])

#gen_steps

open IouSums

/-- The sum of `w` over the contracts of a map. -/
def S (m : Quint.Map Int Iou) (w : Iou → Int) : Int := ssum (Quint.Map.keys m) (fun k => w (Quint.Map.get m k))

theorem supply_iou (m : Quint.Map Int Iou) (i : String) :
    supply (iou m) i = S m (fun c => if c.issuer = i then c.amount else 0) := by
  unfold supply S
  rw [fold_add _ _ (fun k => if (Quint.Map.get (iou m) k).issuer = i then (Quint.Map.get (iou m) k).amount else 0)
    (fun acc k => by split <;> simp_all)]
  rw [ssum_ext (s := Quint.Map.keys (iou m)) (t := Quint.Map.keys m) (fun x => by simp [iou])]
  exact ssum_congr fun x hx => by simp [iou, Quint.Map.get_mapBy _ hx]

theorem heldFrom_iou (m : Quint.Map Int Iou) (o i : String) :
    heldFrom (iou m) o i = S m (fun c => if c.owner = o ∧ c.issuer = i then c.amount else 0) := by
  unfold heldFrom S
  rw [fold_add _ _ (fun k => if (Quint.Map.get (iou m) k).owner = o ∧ (Quint.Map.get (iou m) k).issuer = i
      then (Quint.Map.get (iou m) k).amount else 0)
    (fun acc k => by split <;> (split <;> simp_all))]
  rw [ssum_ext (s := Quint.Map.keys (iou m)) (t := Quint.Map.keys m) (fun x => by simp [iou])]
  exact ssum_congr fun x hx => by simp [iou, Quint.Map.get_mapBy _ hx]

/-- Creating a contract under a fresh id adds its term. -/
theorem S_put {m : Quint.Map Int Iou} {k : Int} (v : Iou) (hk : k ∉ m) (w : Iou → Int) :
    S (Quint.Map.put m k v) w = w v + S m w := by
  unfold S
  rw [ssum_insert (t := Quint.Map.keys m) (k := k) (fun x => by simp) (by simpa using hk)]
  rw [Quint.Map.get_put_self]
  congr 1
  exact ssum_congr fun x hx => by
    have : k ≠ x := fun he => hk (he ▸ (Quint.Map.mem_keys x m).mp hx)
    rw [Quint.Map.get_put_of_ne _ this]

/-- The map after archiving contract `x`, as the generated model writes it. -/
abbrev erase (m : Quint.Map Int Iou) (x : Int) : Quint.Map Int Iou :=
  Quint.Map.mapBy ((Quint.Map.keys m).exclude (Quint.Set.ofList [x])) fun k => Quint.Map.get m k

theorem mem_erase {m : Quint.Map Int Iou} {x y : Int} : y ∈ erase m x ↔ y ∈ m ∧ y ≠ x := by
  simp [erase]

/-- Archiving contract `x` takes its term away. -/
theorem S_erase {m : Quint.Map Int Iou} {x : Int} (hx : x ∈ m) (w : Iou → Int) :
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

/-- `safeIou`, for every party, and the fact that makes it inductive: every contract id is below
`nextCid`, so a new contract never overwrites one. -/
structure Inv (s : State FieldAbstractType) : Prop where
  mint : ∀ i, s.lastActor = i ∨ supply (iou s.Iou_acs) i ≤ supply (iou s.prev_Iou_acs) i
  theft : ∀ o i, (s.lastActor = o ∨ s.lastActor = i) ∨ heldFrom (iou s.Iou_acs) o i ≥ heldFrom (iou s.prev_Iou_acs) o i
  fresh : ∀ k ∈ s.Iou_acs, k < s.nextCid

/-- A step that leaves the `Iou` contracts alone keeps `Inv`. -/
theorem inv_frame {s s' : State FieldAbstractType} (h : Inv s) (hm : s'.Iou_acs = s.Iou_acs)
    (hp : s'.prev_Iou_acs = s.Iou_acs) (hn : s.nextCid ≤ s'.nextCid) : Inv s' where
  mint i := Or.inr (by rw [hm, hp]; exact Int.le_refl _)
  theft o i := Or.inr (by rw [hm, hp]; exact Int.le_refl _)
  fresh k hk := by rw [hm] at hk; exact Int.lt_of_lt_of_le (h.fresh k hk) hn

theorem inv_init {th : Theory} {s : State FieldAbstractType} (hi : Initial th s) : Inv s := by
  cases hi
  exact ⟨fun _ => Or.inr (Int.le_refl _), fun _ _ => Or.inr (Int.le_refl _),
    fun k hk => absurd hk (by simp [Quint.Map.ofList, Quint.Map.empty])⟩

theorem inv_step {th : Theory} {s s' : State FieldAbstractType} (h : Inv s) (hs : Step th s s') : Inv s' := by
  cases hs with
  | create_Iou iss own cur act _ _ amt _ _ _ hpos hsig =>
    have hact : iss = act := by simpa using hsig
    have hfresh : s.nextCid + 0 ∉ s.Iou_acs := fun hm => by have := h.fresh _ hm; omega
    refine ⟨fun i => ?_, fun o i => ?_, fun k hk => ?_⟩ <;> dsimp only at *
    · simp only [supply_iou, S_put _ hfresh]
      by_cases hi : iss = i <;> simp_all
    · simp only [heldFrom_iou, S_put _ hfresh]
      by_cases hc : own = o ∧ iss = i <;> (simp_all; try omega)
    · simp only [Quint.Map.mem_put] at hk
      rcases hk with hk | hk
      · omega
      · have := h.fresh k hk; omega
  | create_SloppyIou => exact inv_frame h rfl rfl (Int.le_add_of_nonneg_right (by decide))
  | SloppyIou_Duplicate => exact inv_frame h rfl rfl (Int.le_add_of_nonneg_right (by decide))
  | SloppyIou_Redeem => exact inv_frame h rfl rfl (Int.le_add_of_nonneg_right (by decide))
  | SloppyIou_Merge => exact inv_frame h rfl rfl (Int.le_add_of_nonneg_right (by decide))
  | SloppyIou_Archive => exact inv_frame h rfl rfl (Int.le_add_of_nonneg_right (by decide))
  | SloppyIou_Reassign => exact inv_frame h rfl rfl (Int.le_add_of_nonneg_right (by decide))
  | Iou_Transfer act no k hk _ _ _ _ howner hpos _ =>
    have hown : (Quint.Map.get s.Iou_acs k).owner = act := by simpa using howner
    have hkm : k ∈ s.Iou_acs := by simpa using hk
    have hfresh : s.nextCid + 0 ∉ erase s.Iou_acs k := fun hm => by
      have := h.fresh _ (mem_erase.mp hm).1; omega
    refine ⟨fun i => ?_, fun o i => ?_, fun j hj => ?_⟩ <;> dsimp only at *
    · simp only [supply_iou, S_put _ hfresh, S_erase hkm]
      exact Or.inr (by split <;> simp_all)
    · simp only [heldFrom_iou, S_put _ hfresh, S_erase hkm]
      by_cases ho : act = o
      · exact Or.inl (Or.inl ho)
      · refine Or.inr ?_
        have : ¬ (Quint.Map.get s.Iou_acs k).owner = o := by rw [hown]; exact ho
        simp only [this, false_and, ite_false]
        split <;> omega
    · simp only [Quint.Map.mem_put, mem_erase] at hj
      rcases hj with hj | ⟨hj, _⟩
      · omega
      · have := h.fresh j hj; omega
  | Iou_Asset_GiveAway act no k hk _ _ _ _ howner hpos _ =>
    have hown : (Quint.Map.get s.Iou_acs k).owner = act := by simpa using howner
    have hkm : k ∈ s.Iou_acs := by simpa using hk
    have hfresh : s.nextCid + 0 ∉ erase s.Iou_acs k := fun hm => by
      have := h.fresh _ (mem_erase.mp hm).1; omega
    refine ⟨fun i => ?_, fun o i => ?_, fun j hj => ?_⟩ <;> dsimp only at *
    · simp only [supply_iou, S_put _ hfresh, S_erase hkm]
      exact Or.inr (by split <;> simp_all)
    · simp only [heldFrom_iou, S_put _ hfresh, S_erase hkm]
      by_cases ho : act = o
      · exact Or.inl (Or.inl ho)
      · refine Or.inr ?_
        have : ¬ (Quint.Map.get s.Iou_acs k).owner = o := by rw [hown]; exact ho
        simp only [this, false_and, ite_false]
        split <;> omega
    · simp only [Quint.Map.mem_put, mem_erase] at hj
      rcases hj with hj | ⟨hj, _⟩
      · omega
      · have := h.fresh j hj; omega
  | Iou_Archive act k hk _ _ _ hiss =>
    have hia : (Quint.Map.get s.Iou_acs k).issuer = act := by simpa using hiss
    have hkm : k ∈ s.Iou_acs := by simpa using hk
    refine ⟨fun i => ?_, fun o i => ?_, fun j hj => ?_⟩ <;> dsimp only at *
    · simp only [supply_iou, S_erase hkm, erase]
      by_cases hi : act = i
      · exact Or.inl hi
      · exact Or.inr (by
          have hc : ¬ (Quint.Map.get s.Iou_acs k).issuer = i := by rw [hia]; exact hi
          simp only [hc, ite_false]; omega)
    · simp only [heldFrom_iou, S_erase hkm, erase]
      by_cases hi : act = i
      · exact Or.inl (Or.inr hi)
      · exact Or.inr (by
          have hc : ¬ ((Quint.Map.get s.Iou_acs k).owner = o ∧ (Quint.Map.get s.Iou_acs k).issuer = i) := by
            rw [hia]; exact fun hc => hi hc.2
          simp only [hc, ite_false]; omega)
    · have := h.fresh j (mem_erase.mp hj).1; simp; omega
  | Iou_Asset_Archive act k hk _ _ _ hiss =>
    have hia : (Quint.Map.get s.Iou_acs k).issuer = act := by simpa using hiss
    have hkm : k ∈ s.Iou_acs := by simpa using hk
    refine ⟨fun i => ?_, fun o i => ?_, fun j hj => ?_⟩ <;> dsimp only at *
    · simp only [supply_iou, S_erase hkm, erase]
      by_cases hi : act = i
      · exact Or.inl hi
      · exact Or.inr (by
          have hc : ¬ (Quint.Map.get s.Iou_acs k).issuer = i := by rw [hia]; exact hi
          simp only [hc, ite_false]; omega)
    · simp only [heldFrom_iou, S_erase hkm, erase]
      by_cases hi : act = i
      · exact Or.inl (Or.inr hi)
      · exact Or.inr (by
          have hc : ¬ ((Quint.Map.get s.Iou_acs k).owner = o ∧ (Quint.Map.get s.Iou_acs k).issuer = i) := by
            rw [hia]; exact fun hc => hi hc.2
          simp only [hc, ite_false]; omega)
    · have := h.fresh j (mem_erase.mp hj).1; simp; omega
  | Iou_Split act k hk _ a _ _ _ howner hpos hlt _ _ hpos2 _ =>
    have hown : (Quint.Map.get s.Iou_acs k).owner = act := by simpa using howner
    have hkm : k ∈ s.Iou_acs := by simpa using hk
    have hfresh1 : s.nextCid + 0 ∉ erase s.Iou_acs k := fun hm => by
      have := h.fresh _ (mem_erase.mp hm).1; omega
    have hfresh2 : ∀ v, s.nextCid + 1 ∉ Quint.Map.put (erase s.Iou_acs k) (s.nextCid + 0) v := fun v hm => by
      simp only [Quint.Map.mem_put] at hm
      rcases hm with hm | hm
      · exact (fun (n : Int) (e : n + 1 = n + 0) => by omega) _ hm
      · have := h.fresh _ (mem_erase.mp hm).1; omega
    refine ⟨fun i => ?_, fun o i => ?_, fun j hj => ?_⟩ <;> dsimp only at *
    · simp only [supply_iou, S_put _ (hfresh2 _), S_put _ hfresh1, S_erase hkm]
      exact Or.inr (by split <;> omega)
    · simp only [heldFrom_iou, S_put _ (hfresh2 _), S_put _ hfresh1, S_erase hkm]
      by_cases ho : act = o
      · exact Or.inl (Or.inl ho)
      · refine Or.inr ?_
        have : ¬ (Quint.Map.get s.Iou_acs k).owner = o := by rw [hown]; exact ho
        simp only [this, false_and, ite_false]
        omega
    · simp only [Quint.Map.mem_put, mem_erase] at hj
      rcases hj with hj | hj | ⟨hj, _⟩
      · omega
      · omega
      · have := h.fresh j hj; omega

theorem safeIou_holds : holds% safeIou := by
  intro th st hr
  have h := reachable_induction (P := fun _ s => Inv s) (fun _ _ _ hi => inv_init hi)
    (fun _ _ _ _ hP hst => inv_step hP hst) th st hr
  exact ⟨fun i _ => h.mint i, fun q _ => h.theft q.1 q.2⟩

/-- info: 'props.safeIou_holds' depends on axioms: [propext, Classical.choice, Quot.sound] -/
#guard_msgs in
#print axioms safeIou_holds

end props
