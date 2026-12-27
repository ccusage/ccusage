use std::{
    env,
    ffi::OsString,
    path::Path,
    process::{Command, exit},
};

fn exempt_library(args: &[OsString]) -> bool {
    let name = match env::var("CARGO_PKG_NAME").as_deref() {
        Ok("ccusage-alloc-counter") => "ccusage_alloc_counter",
        Ok("ccusage-zstd") => "ccusage_zstd",
        _ => return false,
    };
    let Some(dir) = env::var_os("CARGO_MANIFEST_DIR") else {
        return false;
    };
    let Ok(library) = Path::new(&dir).join("src/lib.rs").canonicalize() else {
        return false;
    };
    args.windows(2)
        .any(|pair| pair[0] == "--crate-name" && pair[1] == name)
        && args.iter().any(|arg| {
            Path::new(arg).ends_with("src/lib.rs")
                && Path::new(arg)
                    .canonicalize()
                    .is_ok_and(|path| path == library)
        })
}

fn main() {
    let mut args = env::args_os().skip(1);
    let Some(rustc) = args.next() else {
        eprintln!("forbid-unsafe-rustc: cargo passes the rustc path first");
        exit(2);
    };
    let args: Vec<OsString> = args.collect();
    let mut command = Command::new(rustc);
    command.args(&args);
    if !exempt_library(&args) {
        command.args(["-F", "unsafe_code"]);
    }
    match command.status() {
        Ok(status) => exit(status.code().unwrap_or(1)),
        Err(error) => {
            eprintln!("forbid-unsafe-rustc: run rustc: {error}");
            exit(2);
        }
    }
}
