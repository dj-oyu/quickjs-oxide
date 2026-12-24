use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=abi.S");
    println!("cargo:rerun-if-env-changed=CROSS");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let cross = env::var("CROSS").unwrap_or_else(|_| "aarch64-linux-gnu-".into());
    let run = |tool: &str, args: &[&str]| {
        let output = Command::new(format!("{cross}{tool}"))
            .current_dir(&out)
            .args(args)
            .output()
            .expect("AArch64 binutils");
        assert!(
            output.status.success(),
            "{tool}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let src = fs::canonicalize("abi.S").unwrap();
    run(
        "as",
        &["-mcpu=cortex-a53", src.to_str().unwrap(), "-o", "abi.o"],
    );
    assert!(!run("objdump", &["-r", "abi.o"]).contains("R_AARCH64"));
    run(
        "objcopy",
        &["-O", "binary", "-j", ".text", "abi.o", "text.bin"],
    );
    let symbols = run("nm", &["abi.o"]);
    let leaf = symbols.lines().find(|l| l.ends_with(" add_leaf")).unwrap();
    let offset = usize::from_str_radix(leaf.split_whitespace().next().unwrap(), 16).unwrap();
    let code = fs::read(out.join("text.bin")).unwrap();
    assert!(offset > 16 && offset < code.len() && offset % 4 == 0);
    fs::write(out.join("abi.bin"), &code[..offset]).unwrap();
    fs::write(out.join("leaf.bin"), &code[offset..]).unwrap();
}
