//! Marks a test with the inventory ids it covers.

/// `covers!("F-XXX-01", "T-XXX-02")` expands to nothing. `xtask features`
/// reads the ids from the source text, so the arguments must stay string
/// literals; a misspelt id is silent at compile time and caught only there.
#[macro_export]
macro_rules! covers {
    ($($id:literal),+ $(,)?) => {};
}
