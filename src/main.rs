#![forbid(unsafe_code)]
//! SigmaOS-module-blacklist — kernel module blacklist CLI.
//!
//! Commands:
//!   list                 List all blacklist rules in modprobe.d
//!   blacklisted          List blacklisted module names
//!   add MODULE           Add `blacklist MODULE` to managed file
//!   remove MODULE        Remove `blacklist MODULE` from managed file
//!   check MODULE         Is MODULE blacklisted? (exit 0/1)
//!   loaded MODULE        Is MODULE currently loaded?
//!   available [FILTER]   List modules shipped for running kernel
//!   rules                List all modprobe.d directives
//!
//! Env: SIGMAOS_MODPROBE_D_DIR, SIGMAOS_MODULE_BLACKLIST_FILE,
//! SIGMAOS_MODULES_DIR.

use std::process::ExitCode;

use module_blacklist::ModuleBlacklist;

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-module-blacklist: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-module-blacklist <command>\n\
         \n\
         commands:\n\
         \x20 list\n\
         \x20 blacklisted\n\
         \x20 add MODULE\n\
         \x20 remove MODULE\n\
         \x20 check MODULE\n\
         \x20 loaded MODULE\n\
         \x20 available [FILTER]\n\
         \x20 rules";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        help();
    }
    let mb = ModuleBlacklist::new();
    let need =
        |n: usize| -> Result<String, ExitCode> { args.get(n).cloned().ok_or_else(|| usage()) };
    match args[0].as_str() {
        "list" | "blacklisted" => match mb.blacklisted() {
            Ok(list) => {
                for m in list {
                    println!("{m}");
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "add" => match need(1).and_then(|m| mb.blacklist(&m).map_err(fail)) {
            Ok(()) => {
                println!("blacklisted {}", args[1]);
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
        "remove" => match need(1).and_then(|m| mb.unblacklist(&m).map_err(fail)) {
            Ok(n) => {
                println!("removed {n} rule(s) for {}", args[1]);
                ExitCode::SUCCESS
            }
            Err(code) => code,
        },
        "check" => match need(1).and_then(|m| mb.is_blacklisted(&m).map_err(fail)) {
            Ok(true) => {
                println!("{}: blacklisted", args[1]);
                ExitCode::SUCCESS
            }
            Ok(false) => {
                println!("{}: not blacklisted", args[1]);
                ExitCode::from(1)
            }
            Err(code) => code,
        },
        "loaded" => match need(1) {
            Ok(m) => {
                if mb.is_loaded(&m) {
                    println!("{m}: loaded");
                    ExitCode::SUCCESS
                } else {
                    println!("{m}: not loaded");
                    ExitCode::from(1)
                }
            }
            Err(code) => code,
        },
        "available" => {
            let filter = args.get(1).map(String::as_str).unwrap_or("");
            for m in mb.available_modules() {
                if filter.is_empty() || m.contains(filter) {
                    println!("{m}");
                }
            }
            ExitCode::SUCCESS
        }
        "rules" => match mb.rules() {
            Ok(rules) => {
                for r in rules {
                    println!(
                        "{}:{}: {} {} {}",
                        r.file, r.line, r.directive, r.module, r.args
                    );
                }
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        _ => usage(),
    }
}
