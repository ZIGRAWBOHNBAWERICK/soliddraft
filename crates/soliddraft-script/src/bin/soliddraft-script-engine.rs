//! The engine alone, for tests, whose own process is the test runner. The app and the
//! command line are their own engine; see `soliddraft_script::process`.

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    soliddraft_script::process::serve_when_asked();
}
