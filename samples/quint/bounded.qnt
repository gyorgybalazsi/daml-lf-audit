// The instance that `just veil` model checks with Quint's Veil backend
// (scripts/veil.nu): the generated sample model and its properties, explored
// up to 3 contract ids.
module bounded {
  import props.* from "./props"
  import dar_audit_sample.* from "./dar_audit_sample"

  // State constraint: Veil does not explore a state past 3 contract ids.
  // Without one the state space is infinite, since every create takes a new id.
  val small = nextCid <= 3
}
