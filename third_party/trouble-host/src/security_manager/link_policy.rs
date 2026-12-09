//! Opt-in compatibility is scoped to an unbonded outgoing connection.
pub(crate) const fn legacy_just_works_allowed(
    central: bool,
    bondable: bool,
    explicit: bool,
) -> bool {
    central && !bondable && explicit
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn incoming_phone_links_cannot_inherit_a_remote_exception() {
        for explicit in [false, true] {
            for bondable in [false, true] {
                assert!(!legacy_just_works_allowed(false, bondable, explicit));
            }
        }
        assert!(!legacy_just_works_allowed(true, true, true));
        assert!(!legacy_just_works_allowed(true, false, false));
        assert!(legacy_just_works_allowed(true, false, true));
    }
}
