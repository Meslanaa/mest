//! `mest`: runs the Mest compiler and Cargo that sit next to it, and reports leftovers.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};
use std::{env, fs, io};

mod measure;

const GUIDE: &str = include_str!("../GUIDE.md");
const HELP: &str = "\
The Mest programming language

Usage: mest <command> [options]

  new <name>       Create a new project (add --rs to start from main.rs)
  build [file]     Build a small, optimized program
  run [file]       Build and run the project, or a single .mest or .rs file
  check            Find errors without producing a program
  test             Run the tests
  add <package>    Add a package from crates.io
  report           Show unused code, unused packages, memory use and build leftovers
  profile          Measure processor time, memory, disk use and energy
  compare          Build this project with Rust and Mest, and measure both
  clean            Delete build leftovers
  guide            Print the guide for AI agents and developers
  --version        Print the version

Any other command is passed to cargo unchanged.";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let rest = args.get(1..).unwrap_or_default();
    let result = match args.first().map(String::as_str) {
        None | Some("help" | "--help" | "-h") => {
            println!("{HELP}");
            Ok(0)
        }
        Some("guide") => {
            print!("{GUIDE}");
            Ok(0)
        }
        Some("--version" | "-V") => {
            println!("mest {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some("report") => report(),
        Some("new") => new(rest),
        Some("profile") => measure::profile(rest),
        Some("compare") => measure::compare(rest),
        Some(cmd @ ("build" | "run")) if rest.first().is_some_and(|a| is_source(a)) => single_file(cmd, rest),
        // Only these two default to a release build; `--profile dev` still selects the fast one.
        Some(cmd @ ("build" | "run")) => {
            let own = rest.iter().take_while(|a| *a != "--");
            let chosen = own.into_iter().any(|a| a == "-r" || a == "--release" || a.starts_with("--profile"));
            let mut all = if chosen { vec![] } else { vec!["--release".to_string()] };
            all.extend_from_slice(rest);
            cargo(cmd, &all)
        }
        Some(cmd) => cargo(cmd, rest),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("mest: {e}");
            ExitCode::FAILURE
        }
    }
}

fn tool(name: &str) -> io::Result<PathBuf> {
    let path = env::current_exe()?.with_file_name(format!("{name}{}", env::consts::EXE_SUFFIX));
    if path.is_file() {
        Ok(path)
    } else {
        Err(io::Error::new(io::ErrorKind::NotFound, format!("{} not found", path.display())))
    }
}

fn cargo_command(cmd: &str) -> io::Result<Command> {
    let mut command = Command::new(tool("cargo")?);
    command.arg(cmd).env("RUSTC", tool("rustc")?);
    Ok(command)
}

fn cargo(cmd: &str, args: &[String]) -> io::Result<u8> {
    code(cargo_command(cmd)?.args(args).status()?)
}

fn code(status: ExitStatus) -> io::Result<u8> {
    Ok(status.code().and_then(|c| u8::try_from(c).ok()).unwrap_or(1))
}

fn is_source(arg: &str) -> bool {
    Path::new(arg).extension().is_some_and(|e| e == "mest" || e == "rs")
}

/// Compiles one file without a project. `run` compiles quickly, `build` optimizes.
fn single_file(cmd: &str, args: &[String]) -> io::Result<u8> {
    let source = Path::new(&args[0]);
    let rustc = tool("rustc")?;
    let mut command = Command::new(&rustc);
    command.arg(source).args(["--edition=2024", "-Wmest_memory"]);
    let name = source.with_extension(env::consts::EXE_EXTENSION);
    let name = name.file_name().ok_or_else(|| io::Error::other("the file has no name"))?;
    if cmd == "build" {
        if let Some(extra) = args.get(1) {
            return Err(io::Error::other(format!("unexpected argument `{extra}`")));
        }
        let small = rustc.ancestors().nth(2).map(|root| root.join("lib/mest-small"));
        if let Some(small) = small.filter(|dir| dir.is_dir() && env::var_os("MEST_STD").is_none_or(|v| v != "full")) {
            command.arg("--sysroot").arg(small);
        }
        command.args(["-Copt-level=3", "-Clto=fat", "-Ccodegen-units=1", "-Cstrip=debuginfo", "-o"]).arg(name);
        return code(command.status()?);
    }
    // Every run gets its own folder, so two runs of the same file cannot collide.
    let dir = env::temp_dir().join(format!("mest-run-{}", std::process::id()));
    fs::create_dir_all(&dir)?;
    let program = dir.join(name);
    let mut run = || {
        let built = command.args(["-Copt-level=1", "-o"]).arg(&program).status()?;
        if !built.success() {
            return code(built);
        }
        let own = args[1..].iter().skip(usize::from(args.get(1).is_some_and(|a| a == "--")));
        code(Command::new(&program).args(own).status()?)
    };
    let result = run();
    let _ = fs::remove_dir_all(&dir);
    result
}

const FIRST_PROGRAM: &str = r#"// This is a whole program: no `fn main` needed.
let name = input("What is your name? ")?;
println!("Hello, {name}!");
"#;

fn new(args: &[String]) -> io::Result<u8> {
    let rs = args.iter().any(|a| a == "--rs");
    let args: Vec<String> = args.iter().filter(|a| *a != "--rs").cloned().collect();
    let done = cargo("new", &args)?;
    let with_value = ["--vcs", "--edition", "--name", "--registry", "--color", "--config", "-Z"];
    let folder = (0..args.len())
        .find(|&i| !args[i].starts_with('-') && (i == 0 || !with_value.contains(&args[i - 1].as_str())))
        .map(|i| &args[i]);
    if let (0, false, Some(folder)) = (done, rs, folder) {
        let main = Path::new(folder).join("src").join("main.rs");
        if main.is_file() {
            fs::write(main.with_extension("mest"), FIRST_PROGRAM)?;
            fs::remove_file(main)?;
        }
    }
    Ok(done)
}

fn report() -> io::Result<u8> {
    println!("== Unused code, unused packages and memory use ==");
    // A separate target directory keeps these extra flags from invalidating normal builds.
    let target = target_dir()?;
    let flags = "-Wunused -Wdead_code_pub_in_binary -Wwhole_file_read";
    let status = cargo_command("check")?
        .args(["--quiet", "--target-dir"])
        .arg(target.join("mest-report"))
        .env("RUSTFLAGS", flags)
        .status()?;
    if !status.success() {
        return Ok(1);
    }

    println!("\n== Build directory: {} ==", target.display());
    let mut sizes = BTreeMap::new();
    if target.is_dir() {
        for entry in fs::read_dir(&target)? {
            let entry = entry?;
            sizes.insert(entry.file_name().to_string_lossy().into_owned(), size(&entry.path())?);
        }
    }
    for (name, bytes) in &sizes {
        println!("{:>10.2} MB  {name}", mb(*bytes));
    }
    println!("{:>10.2} MB  total (delete with: mest clean)", mb(sizes.values().sum()));
    Ok(0)
}

fn target_dir() -> io::Result<PathBuf> {
    let out = cargo_command("metadata")?.args(["--no-deps", "--format-version=1"]).output()?;
    if !out.status.success() {
        return Err(io::Error::other(String::from_utf8_lossy(&out.stderr).into_owned()));
    }
    let json = String::from_utf8_lossy(&out.stdout);
    let key = "\"target_directory\":\"";
    let start = json.find(key).ok_or_else(|| io::Error::other("cargo metadata has no target_directory"))? + key.len();
    let end = json[start..].find('"').ok_or_else(|| io::Error::other("malformed cargo metadata"))?;
    Ok(PathBuf::from(json[start..start + end].replace("\\\\", "\\")))
}

fn size(path: &Path) -> io::Result<u64> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Ok(meta.len());
    }
    fs::read_dir(path)?.map(|entry| size(&entry?.path())).sum()
}

fn mb(bytes: u64) -> f64 {
    bytes as f64 / 1e6
}
