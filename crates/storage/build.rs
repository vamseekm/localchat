//! Ensures Cargo rebuilds `storage` whenever embedded Diesel migrations change.

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
