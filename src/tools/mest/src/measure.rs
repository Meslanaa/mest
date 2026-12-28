//! `mest profile` and `mest compare`: what a program costs while it runs.
//!
//! Everything comes from counters that Windows keeps anyway, so the program itself is not changed.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{env, fs, io};

use crate::{cargo_command, code, target_dir, tool};

const PROFILE_HELP: &str = "\
Measures what a program uses while it runs

Usage: mest profile [options] [program] [arguments]
       mest profile [options] -- [arguments]        builds and measures this project

  --runs <n>       Run it n times and show the middle value (default 1)
  --input <file>   Give this file to the program as standard input
  --quiet          Hide what the program prints
  --bin <name>     Which program of the project to measure
  --json <file>    Also write every run to a file";

const COMPARE_HELP: &str = "\
Builds this project with Rust and with Mest, and measures both

Usage: mest compare [options] [-- arguments]

  --runs <n>               Runs of each program (default 10)
  --input <file>           Give this file to the programs as standard input
  --matched                Also build with Rust using lto = \"fat\" and codegen-units = 1
  --rust-toolchain <name>  The rustup toolchain to compare with (default 1.101.0)
  --rust-bin <folder>      Use the rustc.exe and cargo.exe in this folder instead
  --bin <name>             Which program of the project to measure
  --json <file>            Also write every run to a file";

/// One run of a program, with all processes it started.
#[derive(Clone, Copy, Default)]
pub struct Sample {
    wall: f64,
    user: f64,
    kernel: f64,
    /// Processor cycles of the main process. Finer than the times, which move in steps of 16 ms.
    cycles: f64,
    peak_ram: f64,
    mean_ram: f64,
    peak_commit: f64,
    faults: f64,
    read: f64,
    written: f64,
    calls: f64,
    processes: f64,
    /// Energy of the whole processor in joules, other programs included.
    energy: Option<f64>,
    /// Processor time of all other programs meanwhile.
    others: f64,
}

type Field = (&'static str, &'static str, fn(&Sample) -> Option<f64>, fn(f64) -> String);

const FIELDS: &[Field] = &[
    ("Time", "wall_s", |s| Some(s.wall), seconds),
    ("Processor time", "cpu_s", |s| Some(s.user + s.kernel), seconds),
    ("  in the program", "user_s", |s| Some(s.user), seconds),
    ("  in Windows", "kernel_s", |s| Some(s.kernel), seconds),
    ("Processor cycles", "cycles", |s| Some(s.cycles), count),
    ("Peak memory", "peak_ram_bytes", |s| Some(s.peak_ram), bytes),
    ("Average memory", "mean_ram_bytes", |s| Some(s.mean_ram), bytes),
    ("Peak reserved memory", "peak_commit_bytes", |s| Some(s.peak_commit), bytes),
    ("Page faults", "page_faults", |s| Some(s.faults), count),
    ("Read", "read_bytes", |s| Some(s.read), bytes),
    ("Written", "written_bytes", |s| Some(s.written), bytes),
    ("Read and write calls", "io_calls", |s| Some(s.calls), count),
    ("Processes", "processes", |s| Some(s.processes), count),
    ("Energy", "energy_j", |s| s.energy, |v| format!("{v:.2} J")),
];

fn seconds(v: f64) -> String {
    if v < 1.0 { format!("{:.1} ms", v * 1e3) } else { format!("{v:.3} s") }
}

fn bytes(v: f64) -> String {
    match v {
        v if v >= 1e9 => format!("{:.2} GB", v / 1e9),
        v if v >= 1e6 => format!("{:.1} MB", v / 1e6),
        v if v >= 1e3 => format!("{:.1} KB", v / 1e3),
        v => format!("{v:.0} B"),
    }
}

fn count(v: f64) -> String {
    match v {
        v if v >= 1e9 => format!("{:.2} billion", v / 1e9),
        v if v >= 1e6 => format!("{:.2} million", v / 1e6),
        v => format!("{v:.0}"),
    }
}

/// Lower quartile, middle value and upper quartile.
fn spread(samples: &[Sample], get: fn(&Sample) -> Option<f64>) -> Option<[f64; 3]> {
    let mut v: Vec<f64> = samples.iter().filter_map(get).collect();
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let at = |q: f64| {
        let i = q * (v.len() - 1) as f64;
        let (low, high) = (v[i.floor() as usize], v[i.ceil() as usize]);
        low + (high - low) * i.fract()
    };
    Some([at(0.25), at(0.5), at(0.75)])
}

#[derive(Default)]
struct Options {
    runs: Option<usize>,
    input: Option<PathBuf>,
    json: Option<PathBuf>,
    bin: Option<String>,
    toolchain: Option<String>,
    rust_bin: Option<PathBuf>,
    quiet: bool,
    matched: bool,
    help: bool,
    /// `--` was given, so everything after it belongs to the program.
    split: bool,
    rest: Vec<String>,
}

fn options(args: &[String], compare: bool) -> io::Result<Options> {
    let mut o = Options::default();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let mut value = || args.next().cloned().ok_or_else(|| io::Error::other(format!("{arg} needs a value")));
        match arg.as_str() {
            "--runs" => {
                let v = value()?;
                let n = v.parse().ok().filter(|n| *n > 0);
                o.runs = Some(n.ok_or_else(|| io::Error::other(format!("--runs needs a number, not `{v}`")))?);
            }
            "--input" => o.input = Some(value()?.into()),
            "--json" => o.json = Some(value()?.into()),
            "--bin" => o.bin = Some(value()?),
            "--quiet" if !compare => o.quiet = true,
            "--matched" if compare => o.matched = true,
            "--rust-toolchain" if compare => o.toolchain = Some(value()?),
            "--rust-bin" if compare => o.rust_bin = Some(value()?.into()),
            "-h" | "--help" => o.help = true,
            "--" => {
                o.split = true;
                o.rest.extend(args.by_ref().cloned());
            }
            a if a.starts_with('-') || compare => return Err(io::Error::other(format!("unexpected argument `{a}`"))),
            // The first plain word is the program, and what follows is passed on to it.
            a => {
                o.rest.push(a.to_string());
                o.rest.extend(args.by_ref().cloned());
            }
        }
    }
    Ok(o)
}

pub fn profile(args: &[String]) -> io::Result<u8> {
    let o = options(args, false)?;
    if o.help {
        println!("{PROFILE_HELP}");
        return Ok(0);
    }
    let (program, args) = if o.split || o.rest.is_empty() {
        let mut cargo = cargo_command("build")?;
        cargo.arg("--release");
        match built_program(cargo, o.bin.as_deref())? {
            Ok(program) => (program, &o.rest[..]),
            Err(code) => return Ok(code),
        }
    } else {
        if o.bin.is_some() {
            return Err(io::Error::other("--bin is for projects; write the program's arguments after `--`"));
        }
        (PathBuf::from(&o.rest[0]), &o.rest[1..])
    };
    let mut samples = Vec::new();
    for _ in 0..o.runs.unwrap_or(1) {
        let mut command = Command::new(&program);
        command.args(args).stdin(input(&o)?);
        if o.quiet {
            command.stdout(Stdio::null());
        }
        let (sample, status) = imp::run(command)?;
        samples.push(sample);
        if !status.success() {
            show(&samples);
            eprintln!("The program ended with {status}.");
            return code(status);
        }
    }
    show(&samples);
    if let Some(file) = &o.json {
        fs::write(file, json(&[("program", &samples)]))?;
    }
    Ok(0)
}

fn show(samples: &[Sample]) {
    eprintln!();
    for (name, _, get, format) in FIELDS {
        if let Some([low, middle, high]) = spread(samples, *get) {
            let range = if samples.len() > 1 { format!("   {} to {}", format(low), format(high)) } else { String::new() };
            eprintln!("{name:<22}{:>14}{range}", format(middle));
        }
    }
    if samples.len() > 1 {
        eprintln!("\nMiddle value of {} runs, and the range of the middle half.", samples.len());
    }
    if samples.iter().any(|s| s.energy.is_none()) {
        eprintln!("This computer has no energy counter that Windows can read.");
    } else {
        eprintln!("Energy is for the whole processor, with everything else that was running.");
    }
    if let Some(warning) = busy(samples) {
        eprintln!("{warning}");
    }
}

/// Other work on the computer slows the program down and adds to the energy.
fn busy<'a>(samples: impl IntoIterator<Item = &'a Sample>) -> Option<String> {
    let (others, wall) = samples.into_iter().fold((0.0, 0.0), |(o, w), s| (o + s.others, w + s.wall));
    // The times of the system move in steps of 16 ms on every core, so short runs say nothing.
    // Even a quiet computer shows about one core.
    let cores = others / wall;
    (wall > 0.5 && cores > 3.0).then(|| {
        format!("Warning: other programs used {cores:.1} processor cores meanwhile. Close them and measure again.")
    })
}

fn input(o: &Options) -> io::Result<Stdio> {
    Ok(match &o.input {
        Some(file) => File::open(file).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", file.display())))?.into(),
        None => Stdio::inherit(),
    })
}

/// Runs a `cargo build` and returns the program it made, or the exit code if the build failed.
fn built_program(mut cargo: Command, bin: Option<&str>) -> io::Result<Result<PathBuf, u8>> {
    if let Some(bin) = bin {
        cargo.args(["--bin", bin]);
    }
    let out = cargo.arg("--message-format=json-render-diagnostics").stderr(Stdio::inherit()).output()?;
    if !out.status.success() {
        return code(out.status).map(Err);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let key = "\"executable\":\"";
    let mut found: Vec<PathBuf> = text
        .lines()
        .filter_map(|line| {
            let start = line.find(key)? + key.len();
            let end = line[start..].find('"')?;
            Some(PathBuf::from(line[start..start + end].replace("\\\\", "\\")))
        })
        .collect();
    match found.len() {
        1 => Ok(Ok(found.remove(0))),
        0 => Err(io::Error::other("this project does not build a program")),
        _ => {
            let names: Vec<_> = found.iter().filter_map(|p| p.file_stem()).map(|n| n.to_string_lossy()).collect();
            Err(io::Error::other(format!("choose one with --bin: {}", names.join(", "))))
        }
    }
}

pub fn compare(args: &[String]) -> io::Result<u8> {
    let o = options(args, true)?;
    if o.help {
        println!("{COMPARE_HELP}");
        return Ok(0);
    }
    if Path::new("src/main.mest").is_file() {
        return Err(io::Error::other("Rust cannot build main.mest; compare a project that starts from main.rs"));
    }
    let toolchain = o.toolchain.as_deref().unwrap_or("1.101.0");
    let (rustc, cargo) = match &o.rust_bin {
        Some(dir) => (dir.join("rustc.exe"), dir.join("cargo.exe")),
        None => (rustup(toolchain, "rustc")?, rustup(toolchain, "cargo")?),
    };
    let target = target_dir()?.join("mest-compare");
    let mut kinds = vec![("Rust", cargo.clone(), rustc.clone(), false)];
    if o.matched {
        kinds.push(("Rust, matched", cargo, rustc, true));
    }
    kinds.push(("Mest", tool("cargo")?, tool("rustc")?, false));

    let mut programs = Vec::new();
    for (name, cargo, rustc, matched) in kinds {
        eprintln!("Building with {name}");
        let mut command = Command::new(cargo);
        command.args(["build", "--release", "--quiet", "--target-dir"]).arg(target.join(name.replace(", ", "-").to_lowercase()));
        command.env("RUSTC", rustc);
        if matched {
            command.env("CARGO_PROFILE_RELEASE_LTO", "fat").env("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "1");
        }
        match built_program(command, o.bin.as_deref())? {
            Ok(program) => programs.push((name, program, Vec::new())),
            Err(code) => return Ok(code),
        }
    }

    // The programs take turns, and every round starts with another one, so that a computer
    // that gets warmer or busier does not favor either of them. The first round only warms up.
    let runs = o.runs.unwrap_or(10);
    let (outputs, mut first) = (target.join("output"), None);
    let mut same = true;
    let n = programs.len();
    for round in 0..=runs {
        eprint!("\rRound {round} of {runs} ");
        for i in 0..n {
            let (name, program, samples) = &mut programs[(i + round) % n];
            let mut command = Command::new(&*program);
            command.args(&o.rest).stdin(input(&o)?).stdout(File::create(&outputs)?);
            let (sample, status) = imp::run(command)?;
            if !status.success() {
                eprintln!("\nThe program built with {name} ended with {status}.");
                return code(status);
            }
            let output = fs::read(&outputs)?;
            same &= *first.get_or_insert_with(|| output.clone()) == output;
            if round > 0 {
                samples.push(sample);
            }
        }
    }
    let _ = fs::remove_file(&outputs);
    eprintln!("\n");

    print!("{:<22}", "");
    for (name, ..) in &programs {
        print!("{name:>16}");
    }
    println!("   Mest against Rust");
    let sizes: Vec<f64> = programs.iter().map(|p| Ok(fs::metadata(&p.1)?.len() as f64)).collect::<io::Result<_>>()?;
    row("Program size", sizes.iter().map(|s| bytes(*s)), &percent(sizes[n - 1], sizes[0]));
    for (name, _, get, format) in FIELDS {
        let all: Vec<_> = programs.iter().filter_map(|p| spread(&p.2, *get)).collect();
        if all.len() == n {
            row(name, all.iter().map(|s| format(s[1])), &verdict(all[n - 1], all[0]));
        }
    }
    println!("\nMiddle values of {runs} runs each. \"Same\" means less than 2%, or less than the runs differ among themselves.");
    if !same {
        println!("Warning: the programs did not always print the same output, so they may not have done the same work.");
    }
    if let Some(warning) = busy(programs.iter().flat_map(|p| &p.2)) {
        println!("{warning}");
    }
    if let Some(file) = &o.json {
        let all: Vec<_> = programs.iter().map(|p| (p.0, &p.2[..])).collect();
        fs::write(file, json(&all))?;
    }
    Ok(0)
}

fn row(name: &str, values: impl Iterator<Item = String>, last: &str) {
    print!("{name:<22}");
    values.for_each(|v| print!("{v:>16}"));
    println!("   {last}");
}

fn percent(mest: f64, rust: f64) -> String {
    if rust == 0.0 {
        return if mest == 0.0 { "same".into() } else { String::new() };
    }
    let change = (mest / rust - 1.0) * 100.0;
    if change.abs() < 0.05 { "same".into() } else { format!("{:.1}% {}", change.abs(), if change < 0.0 { "less" } else { "more" }) }
}

/// A difference counts only if the middle halves of both sets of runs do not overlap.
fn verdict(mest: [f64; 3], rust: [f64; 3]) -> String {
    let apart = mest[2] < rust[0] || mest[0] > rust[2];
    if apart && (mest[1] - rust[1]).abs() >= 0.02 * rust[1] { percent(mest[1], rust[1]) } else { "same".into() }
}

fn rustup(toolchain: &str, name: &str) -> io::Result<PathBuf> {
    let hint = format!("Rust {toolchain} was not found. Install it with `rustup toolchain install {toolchain}`, or use --rust-bin");
    let out = Command::new("rustup").args(["which", "--toolchain", toolchain, name]).stderr(Stdio::null()).output();
    match out {
        Ok(out) if out.status.success() => Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())),
        _ => Err(io::Error::other(hint)),
    }
}

fn json(sets: &[(&str, &[Sample])]) -> String {
    let run = |s: &Sample| {
        let all: Vec<_> = FIELDS.iter().filter_map(|(_, key, get, _)| Some(format!("\"{key}\": {}", get(s)?))).collect();
        format!("    {{{}, \"other_programs_cpu_s\": {:.3}}}", all.join(", "), s.others)
    };
    let set = |(name, samples): &(&str, &[Sample])| {
        format!("  \"{name}\": [\n{}\n  ]", samples.iter().map(run).collect::<Vec<_>>().join(",\n"))
    };
    let head = format!(
        "  \"mest\": \"{}\",\n  \"processor\": \"{}\",\n  \"threads\": {},\n",
        env!("CARGO_PKG_VERSION"),
        env::var("PROCESSOR_IDENTIFIER").unwrap_or_default().replace(['"', '\\'], ""),
        std::thread::available_parallelism().map_or(0, |n| n.get()),
    );
    format!("{{\n{head}{}\n}}\n", sets.iter().map(set).collect::<Vec<_>>().join(",\n"))
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, ExitStatus};
    use std::ptr::{null, null_mut};
    use std::time::Instant;
    use std::{io, mem};

    use super::Sample;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Default)]
    struct Accounting {
        user: i64,
        kernel: i64,
        period: [i64; 2],
        faults: u32,
        processes: u32,
        active: u32,
        terminated: u32,
        io: Io,
    }

    /// Calls and bytes for reads, writes and everything else.
    #[repr(C)]
    #[derive(Default)]
    struct Io {
        calls: [u64; 3],
        bytes: [u64; 3],
    }

    #[repr(C)]
    #[derive(Default)]
    struct Limits {
        times: [i64; 2],
        flags: u32,
        working_set: [usize; 2],
        active: u32,
        affinity: usize,
        classes: [u32; 2],
        io: Io,
        memory: [usize; 2],
        peak_process: usize,
        peak_job: usize,
    }

    #[repr(C)]
    #[derive(Default)]
    struct Memory {
        size: u32,
        faults: u32,
        peak: usize,
        now: usize,
        rest: [usize; 6],
    }

    #[repr(C)]
    #[derive(Default)]
    struct RawCounter {
        status: u32,
        time: [u32; 2],
        first: i64,
        second: i64,
        multi: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security: *const c_void, name: *const u16) -> Handle;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn QueryInformationJobObject(job: Handle, class: i32, info: *mut c_void, size: u32, used: *mut u32) -> i32;
        fn QueryProcessCycleTime(process: Handle, cycles: *mut u64) -> i32;
        fn K32GetProcessMemoryInfo(process: Handle, info: *mut Memory, size: u32) -> i32;
        fn GetSystemTimes(idle: *mut i64, kernel: *mut i64, user: *mut i64) -> i32;
        fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtResumeProcess(process: Handle) -> i32;
    }
    #[link(name = "pdh")]
    unsafe extern "system" {
        fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut Handle) -> u32;
        fn PdhAddEnglishCounterW(query: Handle, path: *const u16, user: usize, counter: *mut Handle) -> u32;
        fn PdhCollectQueryData(query: Handle) -> u32;
        fn PdhGetRawCounterValue(counter: Handle, kind: *mut u32, value: *mut RawCounter) -> u32;
        fn PdhCloseQuery(query: Handle) -> u32;
    }

    const CREATE_SUSPENDED: u32 = 4;
    const WAIT_TIMEOUT: u32 = 258;

    struct Owned(Handle);
    impl Drop for Owned {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn check(ok: i32) -> io::Result<()> {
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    /// The energy counters of all processor packages.
    struct Meter {
        query: Handle,
        packages: Vec<Handle>,
    }

    impl Meter {
        fn open() -> Option<Meter> {
            let mut meter = Meter { query: null_mut(), packages: Vec::new() };
            if unsafe { PdhOpenQueryW(null(), 0, &mut meter.query) } != 0 {
                return None;
            }
            for package in 0..4 {
                let path: Vec<u16> = format!("\\Energy Meter(RAPL_Package{package}_PKG)\\Energy\0").encode_utf16().collect();
                let mut counter = null_mut();
                if unsafe { PdhAddEnglishCounterW(meter.query, path.as_ptr(), 0, &mut counter) } == 0 {
                    meter.packages.push(counter);
                }
            }
            unsafe { PdhCollectQueryData(meter.query) };
            meter.packages.retain(|c| read(*c).is_some());
            (!meter.packages.is_empty()).then_some(meter)
        }

        fn joules(&self) -> Option<f64> {
            unsafe { PdhCollectQueryData(self.query) };
            self.packages.iter().map(|c| read(*c)).sum()
        }
    }

    impl Drop for Meter {
        fn drop(&mut self) {
            unsafe { PdhCloseQuery(self.query) };
        }
    }

    fn read(counter: Handle) -> Option<f64> {
        let mut raw = RawCounter::default();
        let status = unsafe { PdhGetRawCounterValue(counter, null_mut(), &mut raw) };
        // The counter is in picowatt-hours. Status 0 and 1 both mean valid data.
        (status == 0 && raw.status <= 1).then(|| raw.first as f64 * 3600e-12)
    }

    /// Processor time that all programs together have used so far.
    fn system_time() -> f64 {
        let (mut idle, mut kernel, mut user) = (0, 0, 0);
        // The kernel time includes the idle time.
        unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
        (kernel + user - idle) as f64 / 1e7
    }

    fn job_info<T: Default>(job: &Owned, class: i32) -> io::Result<T> {
        let mut info = T::default();
        check(unsafe { QueryInformationJobObject(job.0, class, (&raw mut info).cast(), mem::size_of::<T>() as u32, null_mut()) })?;
        Ok(info)
    }

    pub fn run(mut command: Command) -> io::Result<(Sample, ExitStatus)> {
        let job = Owned(unsafe { CreateJobObjectW(null(), null()) });
        if job.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        let meter = Meter::open();
        // The program waits until it is in the job, so that nothing it does is missed.
        let mut child = command.creation_flags(CREATE_SUSPENDED).spawn().map_err(|e| {
            io::Error::new(e.kind(), format!("could not start {}: {e}", command.get_program().display()))
        })?;
        let process: Handle = child.as_raw_handle().cast();
        if let Err(e) = check(unsafe { AssignProcessToJobObject(job.0, process) }) {
            let _ = child.kill();
            return Err(e);
        }
        let before = meter.as_ref().and_then(Meter::joules);
        let system = system_time();
        let start = Instant::now();
        if unsafe { NtResumeProcess(process) } < 0 {
            let _ = child.kill();
            return Err(io::Error::other("could not start the program"));
        }
        let mut memory = Memory { size: mem::size_of::<Memory>() as u32, ..Default::default() };
        let (mut sum, mut looks) = (0.0, 0u32);
        while unsafe { WaitForSingleObject(process, 10) } == WAIT_TIMEOUT {
            check(unsafe { K32GetProcessMemoryInfo(process, &mut memory, memory.size) })?;
            sum += memory.now as f64;
            looks += 1;
        }
        let wall = start.elapsed().as_secs_f64();
        let system = system_time() - system;
        let after = meter.as_ref().and_then(Meter::joules);
        let status = child.wait()?;

        check(unsafe { K32GetProcessMemoryInfo(process, &mut memory, memory.size) })?;
        let mut cycles = 0;
        check(unsafe { QueryProcessCycleTime(process, &mut cycles) })?;
        let used: Accounting = job_info(&job, 8)?;
        let limits: Limits = job_info(&job, 9)?;
        let sample = Sample {
            wall,
            user: used.user as f64 / 1e7,
            kernel: used.kernel as f64 / 1e7,
            cycles: cycles as f64,
            peak_ram: memory.peak as f64,
            mean_ram: if looks == 0 { memory.peak as f64 } else { sum / f64::from(looks) },
            peak_commit: limits.peak_job as f64,
            faults: f64::from(used.faults),
            read: used.io.bytes[0] as f64,
            written: used.io.bytes[1] as f64,
            calls: (used.io.calls[0] + used.io.calls[1]) as f64,
            processes: f64::from(used.processes),
            energy: before.zip(after).map(|(a, b)| b - a),
            others: (system - (used.user + used.kernel) as f64 / 1e7).max(0.0),
        };
        Ok((sample, status))
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::process::{Command, ExitStatus};

    pub fn run(_: Command) -> io::Result<(super::Sample, ExitStatus)> {
        Err(io::Error::other("measuring works only on Windows for now"))
    }
}
