// Hand-written properties for the quotes fixture (issue #73). This module
// imports "./quotes": put a copy of it and the model, named quotes.qnt, in
// one directory (the tests use target/quotes-test/<mode>/):
//
//   lfaudit quint lfaudit-quotes-1.0.0.dar -o quotes.qnt
//   quint run props.qnt --main=props --step=noteStep --invariant=asDaml --backend=typescript
//
// uint strings have no escapes: a backslash is an ordinary character, and
// lfaudit writes a double quote as the private-use pair U+E000 U+E001. The
// literals below hold those two characters where Daml's texts hold `"`.
module props {
  import lfaudit_quotes.* from "./quotes"

  // Daml's texts: say "hi" / C:\dir\ / \" / a" / a# / a\
  pure val QUOTED: str = "say hi"
  pure val PATH: str = "C:\dir\"
  pure val BOTH: str = "\"

  // Every Out holds Daml's texts: Write the three as they are, Sorted
  // `a"` < `a#` < `a\` in Daml's code point order, Check "other" (no
  // note's text equals QUOTED in the model's domain) and two of them.
  val asDaml: bool = Out_acs.keys().forall(k => {
    val o = Out_acs.get(k)
    (o.a == QUOTED and o.b == PATH and o.c == BOTH)
    or (o.a == "a" and o.b == "a#" and o.c == "a\")
    or (o.a == "other" and o.b == PATH and o.c == BOTH)
  })
  // Witness: Sorted is reached (should be violated).
  val noSorted: bool = Out_acs.keys().forall(k => Out_acs.get(k).b != "a#")

  action noteStep = if (Note_acs.keys().size() == 0) create_Note
    else any { Note_Write, Note_Sorted, Note_Check }
}
