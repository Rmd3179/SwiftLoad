// Build script for SwiftLoad
// Compiles the Slint UI

fn main() {
    slint_build::compile("src/swiftload.slint").expect("Failed to compile UI");
}
