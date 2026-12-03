// SPDX-License-Identifier: AGPL-3.0-or-later
// Exports of libsigmo_calls.so: rustc links a cdylib with a version script of its own that lists the #[no_mangle]
// functions of all crates as global and everything else as local (a second version script cannot be combined
// with it). Of the dependencies only cubeb-core has such a function, a hook for cubeb's C logging; symbols of the
// Rust libraries (rlib archives) are hidden here, so that only the C interface of include/sigmo_calls.h remains.
fn main() {
    println!("cargo:rustc-cdylib-link-arg=-Wl,--exclude-libs,ALL");
}
