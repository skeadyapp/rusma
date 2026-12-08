//! End-to-end tests for Rusma.

#[allow(clippy::all, unused_imports)]
pub mod generated {
    include!(concat!(env!("OUT_DIR"), "/generated.rs"));
}

#[allow(clippy::all, unused_imports)]
pub mod generated_pg {
    include!(concat!(env!("OUT_DIR"), "/generated_pg.rs"));
}
