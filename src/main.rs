#[cfg(target_os = "linux")]
mod bolt;
#[cfg(target_os = "linux")]
mod linux_main;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod native;
#[cfg(windows)]
#[path = "windows.rs"]
mod native;
#[cfg(any(windows, target_os = "macos", test))]
mod simple;

#[cfg(target_os = "linux")]
fn main() {
    linux_main::main()
}

#[cfg(any(windows, target_os = "macos"))]
fn main() -> std::io::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let help = "mehardware <check|apply|remove> FILE\nUse a [main] section with one source = target per line.";
    match args.as_slice() {
        [] => println!("{help}"),
        [flag] if flag == "-h" || flag == "--help" => println!("{help}"),
        [flag] if flag == "-v" || flag == "--version" => {
            println!("mehardware {}", env!("KEYD_BUILD_VERSION"))
        }
        [verb, file] if verb == "apply" || verb == "check" || verb == "remove" => {
            let pairs = simple::parse(&std::fs::read_to_string(file)?)?;
            if verb == "check" {
                println!("{} mappings valid", pairs.len());
            } else {
                native::apply(&pairs, verb == "remove")?;
            }
        }
        _ => return Err(std::io::Error::other(help)),
    }
    Ok(())
}
