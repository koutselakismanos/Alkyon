use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn main() {
    println!("cargo:rerun-if-changed=commit.txt");
    // git archive substitutes the revision before COPR unpacks the source without .git.
    let archive = include_str!("commit.txt").trim();
    let hash = if archive.starts_with('$') && std::path::Path::new("../../.git").exists() {
        for name in ["HEAD", "packed-refs"].into_iter().map(String::from).chain(git(&["symbolic-ref", "-q", "HEAD"])) {
            if let Some(path) = git(&["rev-parse", "--git-path", &name]) && std::path::Path::new(&path).exists() {
                println!("cargo:rerun-if-changed={path}");
            }
        }
        git(&["rev-parse", "HEAD"]).unwrap_or_default()
    } else {
        archive.to_owned()
    };
    if matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        println!("cargo:rustc-env=ALKYON_COMMIT={}", &hash[..8]);
    }
}
