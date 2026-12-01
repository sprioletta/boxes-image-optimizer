use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is not set"),
    );
    let counter_path = manifest_dir.join(".build-number");

    let previous = fs::read_to_string(&counter_path)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let build_number = previous + 1;

    let temporary_path = manifest_dir.join(".build-number.tmp");
    fs::write(&temporary_path, format!("{build_number}\n"))
        .expect("failed to write the build number");
    fs::rename(&temporary_path, &counter_path)
        .expect("failed to update the build number");

    println!("cargo:rustc-env=BUILD_NUMBER={build_number}");
}
