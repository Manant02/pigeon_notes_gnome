//! Bakes the build number into the app: the number of commits, like the Android app's
//! versionCode. CI passes it as PIGEON_BUILD; local builds count the commits themselves.

use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=PIGEON_BUILD");
    println!("cargo:rerun-if-changed=../.git/HEAD");
    println!("cargo:rerun-if-changed=../.git/refs/heads");
    let build = std::env::var("PIGEON_BUILD").ok().filter(|b| b.parse::<u32>().is_ok()).unwrap_or_else(|| {
        Command::new("git")
            .args(["rev-list", "--count", "HEAD"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_else(|| "0".into())
    });
    println!("cargo:rustc-env=PIGEON_BUILD={build}");
}
