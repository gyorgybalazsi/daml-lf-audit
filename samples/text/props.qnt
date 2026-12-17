// Hand-written properties for the text fixture (issue #71). This module
// imports "./text": put a copy of it and the model, named text.qnt, in one
// directory (the tests use target/text-test/<mode>/):
//
//   lfaudit quint lfaudit-text-1.0.0.dar --amounts 0,1,2,3,4,5 -o text.qnt
//
// (`--amounts` lets Rewrite's `n` reach every text of `pick`.)
//   quint run props.qnt --main=props --step=wordStep --invariant=asDaml --backend=typescript
//
// Default mode only: with --any-value the exploded text of a Word is an
// unknown value, so Measure and Limit are approximated.
//
// A Word holds a party's name or one of `pick`'s texts. DAML is what Daml
// computes for each: the length in code points, isDigit, isAlphaNum, the
// slug test (a dash or alphanumeric, not empty), the number of "a"s (nA), and
// whether the text sorts before "b"; `first` whether its first code
// point does (Limit's `early`).
module props {
  import lfaudit_text.* from "./text"

  type Expect = { len: int, digits: bool, alnum: bool, slug: bool, nA: int, early: bool, first: bool }

  pure val DAML: str -> Expect = Map(
    "" -> { len: 0, digits: false, alnum: false, slug: false, nA: 0, early: true, first: false },
    "7" -> { len: 1, digits: true, alnum: true, slug: true, nA: 0, early: true, first: true },
    "42" -> { len: 2, digits: true, alnum: true, slug: true, nA: 0, early: true, first: true },
    "a-b" -> { len: 3, digits: false, alnum: false, slug: true, nA: 1, early: true, first: true },
    "Zz9" -> { len: 3, digits: false, alnum: true, slug: true, nA: 0, early: true, first: true },
    "héllo" -> { len: 5, digits: false, alnum: false, slug: false, nA: 0, early: false, first: false },
    "alice" -> { len: 5, digits: false, alnum: true, slug: true, nA: 1, early: true, first: true },
    "bob" -> { len: 3, digits: false, alnum: true, slug: true, nA: 0, early: false, first: false },
    "bank" -> { len: 4, digits: false, alnum: true, slug: true, nA: 1, early: false, first: false },
    // Fixed's results on literals: length "héllo", isDigit "042",
    // isAlphaNum "a-b", the slug test on "a-b", the "a"s of "banana", and
    // whether "ab" explodes to "a" first (and "a" < "b").
    "fixed" -> { len: 5, digits: true, alnum: false, slug: true, nA: 3, early: true, first: false }
  )

  // Every Out from Measure or Fixed holds Daml's results for its text; every Out
  // from Limit (len -1) has a text of at most 3 code points, and `early`
  // tells whether its first code point sorts before "b".
  val asDaml: bool = Out_acs.keys().forall(k => {
    val o = Out_acs.get(k)
    if (o.len == -1) DAML.get(o.text).len <= 3 and o.early == DAML.get(o.text).first
    else {
      val e = DAML.get(o.text)
      o.len == e.len and o.digits == e.digits and o.alnum == e.alnum
        and o.slug == e.slug and o.nA == e.nA and o.early == e.early
    }
  })
  // Witness: Measure reaches the non-ASCII text (should be violated).
  val noHello: bool = Out_acs.keys().forall(k => Out_acs.get(k).text != "héllo")
  // Witness: Fixed is reached (should be violated).
  val noFixed: bool = Out_acs.keys().forall(k => Out_acs.get(k).text != "fixed")
  // Witness: Limit passes for some text (should be violated).
  val noLimit: bool = Out_acs.keys().forall(k => Out_acs.get(k).len != -1)

  action wordStep = if (Word_acs.keys().size() == 0) create_Word
    else any { Word_Rewrite, Word_Measure, Word_Fixed, Word_Limit }
}
