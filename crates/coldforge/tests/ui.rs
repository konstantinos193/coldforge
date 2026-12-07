#![cfg(feature = "runtime")]
#![allow(missing_docs)]

#[test]
fn macro_diagnostics_point_to_user_code() {
    let tests = trybuild::TestCases::new();
    tests.compile_fail("tests/ui/fail/*.rs");
    tests.compile_fail("tests/ui/client/fail/*.rs");
    tests.pass("tests/ui/client/pass/*.rs");
    tests.pass("tests/ui/pass/*.rs");
}
