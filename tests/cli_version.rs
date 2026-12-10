use std::process::Command;

#[test]
fn version_flags_print_the_installed_version() {
    for flag in ["-v", "-V", "--version"] {
        let output = Command::new(env!("CARGO_BIN_EXE_loccle"))
            .arg(flag)
            .output()
            .expect("run loccle");

        assert!(output.status.success(), "{flag}: {:?}", output.stderr);
        assert_eq!(
            String::from_utf8(output.stdout).unwrap().trim_end(),
            concat!("loccle ", env!("CARGO_PKG_VERSION")),
            "{flag}"
        );
    }
}
