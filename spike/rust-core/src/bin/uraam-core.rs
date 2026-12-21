//! Demonstration CLI for the URAAM Rust-core spike.
//!
//! Every command is offline and read-only. The CLI exists so the differential
//! harness can drive the same library code the future API would use.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use uraam_core::catalogue::Catalogue;
use uraam_core::inventory::InstalledPackages;
use uraam_core::package::PackageId;
use uraam_core::policy::{PackageVerdict, classify, require_catalogue_for_apply, revalidate_batch};
use uraam_core::profile::{ValidatorPaths, validate};
use uraam_core::profile_loader::load_profile_packages;
use uraam_core::protection::{Protection, ProtectionMatch};
use uraam_core::selection::Selection;

fn main() -> ExitCode {
    let mut argv = std::env::args().skip(1);
    let Some(command) = argv.next() else {
        print_help();
        return ExitCode::from(2);
    };
    if command == "--help" || command == "-h" || command == "help" {
        print_help();
        return ExitCode::SUCCESS;
    }
    let rest: Vec<String> = argv.collect();
    let result = match command.as_str() {
        "validate-profiles" => validate_profiles(&rest),
        "classify" => classify_packages(&rest),
        "revalidate" => revalidate(&rest),
        "is-protected" => is_protected(&rest),
        "parse-selection" => parse_selection(&rest),
        "load-profile" => load_profile(&rest),
        other => {
            eprintln!("error: unknown command: {other}");
            print_help();
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(code) => code,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::from(2)
        }
    }
}

fn print_help() {
    println!(
        "uraam-core - offline URAAM policy spike

Usage:
  uraam-core validate-profiles [--root DIR] [--config-dir DIR] [--uad FILE] [--manifest FILE] [FILE...]
  uraam-core classify --catalogue FILE --installed FILE (--profile FILE | PACKAGE...)
  uraam-core revalidate --catalogue FILE --installed FILE --profile FILE --selected LIST
  uraam-core is-protected PACKAGE...
  uraam-core parse-selection COUNT INPUT
  uraam-core load-profile FILE...

classify prints one line per package: id<TAB>VERDICT[<TAB>risk].
revalidate applies a manual selection to the selectable candidates and
re-checks the whole batch, like the engine's apply-time revalidation.
--installed expects raw `pm list packages` output (package:<id> lines)."
    );
}

struct Parsed {
    options: BTreeMap<String, Vec<String>>,
    positionals: Vec<String>,
}

fn parse_args(args: &[String]) -> Result<Parsed, String> {
    let mut options: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut positionals = Vec::new();
    let mut index = 0;
    let mut only_positionals = false;
    while index < args.len() {
        let arg = &args[index];
        if only_positionals {
            positionals.push(arg.clone());
        } else if arg == "--" {
            only_positionals = true;
        } else if let Some(name) = arg.strip_prefix("--") {
            let (name, inline) = match name.split_once('=') {
                Some((name, value)) => (name, Some(value.to_owned())),
                None => (name, None),
            };
            let value = match inline {
                Some(value) => value,
                None => {
                    index += 1;
                    args.get(index)
                        .cloned()
                        .ok_or_else(|| format!("option --{name} needs a value"))?
                }
            };
            options.entry(name.to_owned()).or_default().push(value);
        } else {
            positionals.push(arg.clone());
        }
        index += 1;
    }
    Ok(Parsed {
        options,
        positionals,
    })
}

fn single<'a>(parsed: &'a Parsed, name: &str) -> Result<Option<&'a str>, String> {
    let values = parsed.options.get(name);
    match values {
        None => Ok(None),
        Some(values) if values.len() == 1 => Ok(Some(&values[0])),
        Some(_) => Err(format!("option --{name} may only be given once")),
    }
}

fn required<'a>(parsed: &'a Parsed, name: &str) -> Result<&'a str, String> {
    single(parsed, name)?.ok_or_else(|| format!("missing required option --{name}"))
}

fn load_catalogue(parsed: &Parsed) -> Result<Catalogue, String> {
    let catalogue = required(parsed, "catalogue")?;
    let manifest = match single(parsed, "manifest")? {
        Some(manifest) => PathBuf::from(manifest),
        None => Path::new(catalogue)
            .parent()
            .unwrap_or(Path::new("."))
            .join("source.json"),
    };
    Catalogue::load(Path::new(catalogue), &manifest).map_err(|error| error.to_string())
}

fn load_installed(parsed: &Parsed) -> Result<InstalledPackages, String> {
    let path = required(parsed, "installed")?;
    let raw = fs::read_to_string(path).map_err(|error| format!("{path}: {error}"))?;
    InstalledPackages::parse_pm_output(&raw, false).map_err(|error| error.to_string())
}

fn profile_packages(parsed: &Parsed) -> Result<Vec<PackageId>, String> {
    let mut packages = Vec::new();
    if let Some(profile) = single(parsed, "profile")? {
        packages = load_profile_packages(Path::new(profile)).map_err(|error| error.to_string())?;
    }
    for value in &parsed.positionals {
        packages.push(
            PackageId::parse_profile(value)
                .map_err(|error| format!("{value:?}: not a valid profile package ID ({error})"))?,
        );
    }
    if packages.is_empty() {
        return Err("no packages: pass PACKAGE... or --profile FILE".to_owned());
    }
    Ok(packages)
}

fn classify_packages(args: &[String]) -> Result<ExitCode, String> {
    let parsed = parse_args(args)?;
    let catalogue = load_catalogue(&parsed)?;
    let installed = load_installed(&parsed)?;
    let packages = profile_packages(&parsed)?;
    for package in packages {
        let verdict = classify(&package, &installed, Some(&catalogue), Protection::URAAM);
        match &verdict {
            PackageVerdict::Selectable(item) => {
                println!("{package}\t{}\t{}", verdict.label(), item.risk().label())
            }
            _ => println!("{package}\t{}", verdict.label()),
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn revalidate(args: &[String]) -> Result<ExitCode, String> {
    let parsed = parse_args(args)?;
    let catalogue = load_catalogue(&parsed)?;
    require_catalogue_for_apply(Some(&catalogue)).map_err(|_| "catalogue unavailable")?;
    let installed = load_installed(&parsed)?;
    let packages = profile_packages(&parsed)?;
    let selected_text = required(&parsed, "selected")?;

    let candidates: Vec<_> = packages
        .iter()
        .filter_map(|package| {
            match classify(package, &installed, Some(&catalogue), Protection::URAAM) {
                PackageVerdict::Selectable(item) => Some(item),
                _ => None,
            }
        })
        .collect();
    let selection =
        Selection::parse(selected_text, candidates.len()).map_err(|error| error.to_string())?;
    let selected: Vec<_> = selection
        .indices()
        .iter()
        .map(|index| candidates[*index].clone())
        .collect();
    let result = revalidate_batch(&selected, &installed, Some(&catalogue), Protection::URAAM);
    if result.is_ready() {
        println!(
            "READY planned={} eligible={}",
            result.planned(),
            result.eligible()
        );
        Ok(ExitCode::SUCCESS)
    } else {
        println!(
            "REFUSED planned={} eligible={}",
            result.planned(),
            result.eligible()
        );
        for refusal in result.refusals() {
            println!("{}\t{:?}", refusal.package, refusal.reason);
        }
        Ok(ExitCode::FAILURE)
    }
}

fn is_protected(args: &[String]) -> Result<ExitCode, String> {
    if args.is_empty() {
        return Err("is-protected needs at least one package".to_owned());
    }
    for package in args {
        let matched = Protection::URAAM.classify(package);
        let flag = if matched == ProtectionMatch::None {
            "0"
        } else {
            "1"
        };
        println!("{package}\t{flag}\t{matched:?}");
    }
    Ok(ExitCode::SUCCESS)
}

fn load_profile(args: &[String]) -> Result<ExitCode, String> {
    if args.is_empty() {
        return Err("load-profile needs at least one file".to_owned());
    }
    let mut failed = false;
    for file in args {
        match load_profile_packages(Path::new(file)) {
            Ok(packages) => {
                let ids: Vec<&str> = packages.iter().map(PackageId::as_str).collect();
                println!("{file}\tOK\t{}", ids.join(","));
            }
            Err(error) => {
                println!("{file}\tERROR\t{error}");
                failed = true;
            }
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

fn parse_selection(args: &[String]) -> Result<ExitCode, String> {
    if args.len() != 2 {
        return Err("parse-selection needs COUNT and INPUT".to_owned());
    }
    let count: usize = args[0]
        .parse()
        .map_err(|_| format!("invalid candidate count: {}", args[0]))?;
    match Selection::parse(&args[1], count) {
        Ok(selection) => {
            let indices: Vec<String> = selection
                .indices()
                .iter()
                .map(|index| index.to_string())
                .collect();
            println!("{}", indices.join(" "));
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => {
            eprintln!("refused: {error}");
            Ok(ExitCode::FAILURE)
        }
    }
}

fn validate_profiles(args: &[String]) -> Result<ExitCode, String> {
    let parsed = parse_args(args)?;
    let root = match single(&parsed, "root")? {
        Some(root) => PathBuf::from(root),
        None => std::env::current_dir().map_err(|error| error.to_string())?,
    };
    let mut paths = ValidatorPaths::for_root(root);
    if let Some(config_dir) = single(&parsed, "config-dir")? {
        paths.config_dir = PathBuf::from(config_dir);
    }
    if let Some(uad) = single(&parsed, "uad")? {
        paths.uad_file = PathBuf::from(uad);
    }
    if let Some(manifest) = single(&parsed, "manifest")? {
        paths.manifest = PathBuf::from(manifest);
    }
    let requested: Vec<PathBuf> = parsed.positionals.iter().map(PathBuf::from).collect();
    match validate(&paths, &requested) {
        Ok(outcome) if outcome.is_success() => {
            if outcome.validated == 0 {
                println!("No changed JSON profiles to validate.");
            } else {
                println!("{}", outcome.summary());
            }
            Ok(ExitCode::SUCCESS)
        }
        Ok(outcome) => {
            println!("URAAM debloat configuration validation FAILED:");
            for error in &outcome.errors {
                println!(" - {error}");
            }
            Ok(ExitCode::FAILURE)
        }
        Err(error) => {
            eprintln!("{error}");
            Ok(ExitCode::FAILURE)
        }
    }
}
