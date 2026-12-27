//! Installs Mest for the current user: downloads the toolchain, checks it, unpacks it and adds it
//! to the user's PATH. Downloading and unpacking use the curl and tar that come with Windows.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::{env, fs, io};

const DIST: &str = "https://github.com/Meslanaa/mest/releases/latest/download";
const ZIP: &str = "mest-x86_64-pc-windows-msvc.zip";
const VISUAL_STUDIO: &str = "https://aka.ms/vs/17/release/vs_community.exe";
const HELP: &str = "Installs Mest for the current user.

Usage: mest-init [options]

  -y, --yes          Do not ask questions
  --dir <folder>     Install to this folder
  --no-modify-path   Leave PATH as it is
  -h, --help         Show this text

MEST_HOME also sets the folder. MEST_DIST sets the address to download from.";

type Result<T> = std::result::Result<T, String>;

struct Options {
    yes: bool,
    path: bool,
    dir: PathBuf,
}

fn main() -> ExitCode {
    let options = match parse(env::args().skip(1)) {
        Ok(Some(options)) => options,
        Ok(None) => {
            println!("{HELP}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("error: {e}\n\n{HELP}");
            return ExitCode::FAILURE;
        }
    };
    let ask = !options.yes;
    let result = run(options);
    if let Err(e) = &result {
        eprintln!("\nerror: {e}");
    }
    if ask {
        // A window opened by a double click would close before the text can be read.
        println!("\nPress Enter to close.");
        read_line();
    }
    if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Option<Options>> {
    let (mut yes, mut path, mut dir) = (false, true, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-y" | "--yes" => yes = true,
            "--no-modify-path" => path = false,
            "--dir" => dir = Some(PathBuf::from(args.next().ok_or("--dir needs a folder")?)),
            "-h" | "--help" => return Ok(None),
            _ => return Err(format!("unknown option {arg}")),
        }
    }
    let set = |name| env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let dir = dir
        .or_else(|| set("MEST_HOME"))
        .or_else(|| set("LOCALAPPDATA").map(|d| d.join("Mest")))
        .ok_or("no folder to install to, use --dir")?;
    Ok(Some(Options { yes, path, dir }))
}

fn run(mut options: Options) -> Result<()> {
    println!("Welcome to Mest!\n");
    if !options.yes {
        loop {
            println!("Mest will be installed to {}", options.dir.display());
            if options.path {
                println!("and its commands will be added to your PATH.");
            }
            println!("\n1) Install (just press Enter)\n2) Choose another folder\n3) Cancel");
            match read_line().as_deref() {
                Some("" | "1") => break,
                Some("2") => {
                    println!("Folder:");
                    match read_line() {
                        Some(dir) if !dir.is_empty() => {
                            options.dir = PathBuf::from(dir.trim_matches('"'));
                        }
                        _ => {}
                    }
                }
                Some("3") | None => {
                    println!("Nothing was installed.");
                    return Ok(());
                }
                Some(_) => println!("Type 1, 2 or 3.\n"),
            }
        }
    }
    let dir = std::path::absolute(&options.dir)
        .map_err(|e| format!("{}: {e}", options.dir.display()))?;
    install(&dir)?;
    let bin = dir.join("bin");
    if options.path {
        path::add(&bin.display().to_string())?;
    }
    println!("\nMest is installed in {}", dir.display());
    build_tools(!options.yes)?;
    if options.path {
        println!("\nOpen a new terminal and try:\n\n    mest new hello\n    cd hello\n    mest run");
    }
    Ok(())
}

fn install(dir: &Path) -> Result<()> {
    let at = |p: &Path| {
        let p = p.display().to_string();
        move |e: io::Error| format!("{p}: {e}")
    };
    let used = fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some());
    if used && !dir.join("bin").join("mest.exe").is_file() {
        return Err(format!("{} holds other files, choose another folder", dir.display()));
    }
    let (Some(parent), Some(name)) = (dir.parent(), dir.file_name()) else {
        return Err(format!("{} is a drive, choose a folder on it", dir.display()));
    };
    // Work next to the target. Folders can only be moved within one drive.
    let beside = |suffix: &str| {
        let mut name = name.to_os_string();
        name.push(format!(".{suffix}-{}", std::process::id()));
        parent.join(name)
    };
    let (new, old) = (beside("new"), beside("old"));
    fs::create_dir_all(&new).map_err(at(&new))?;
    let result = (|| {
        fetch(&new)?;
        if dir.exists() {
            fs::rename(dir, &old).map_err(|e| {
                format!("{}: {e}\nClose programs that use Mest and try again.", dir.display())
            })?;
        }
        if let Err(e) = fs::rename(new.join("mest"), dir) {
            let _ = fs::rename(&old, dir);
            return Err(format!("{}: {e}", dir.display()));
        }
        Ok(())
    })();
    let _ = fs::remove_dir_all(&new);
    if result.is_ok() && old.exists() {
        let _ = fs::remove_dir_all(&old);
    }
    result
}

/// Downloads and unpacks the toolchain, which ends up in `dir\mest`.
fn fetch(dir: &Path) -> Result<()> {
    let dist = env::var("MEST_DIST").unwrap_or_else(|_| DIST.into());
    println!("Downloading Mest (about 130 MB)");
    download(dir, &format!("{dist}/{ZIP}"), ZIP)?;
    let sum = format!("{ZIP}.sha256");
    download(dir, &format!("{dist}/{sum}"), &sum)?;
    let sum = fs::read_to_string(dir.join(sum)).map_err(|e| e.to_string())?;
    let wanted = sum.split_whitespace().next().unwrap_or_default();
    let out = system(dir, "certutil.exe")
        .args(["-hashfile", ZIP, "SHA256"])
        .output()
        .map_err(|e| format!("certutil: {e}"))?;
    // The words around the hash depend on the language of Windows.
    let out = String::from_utf8_lossy(&out.stdout);
    let is_hash = |l: &&str| l.len() == 64 && l.bytes().all(|b| b.is_ascii_hexdigit());
    let found = out.lines().map(str::trim).find(is_hash).ok_or("could not check the download")?;
    if !found.eq_ignore_ascii_case(wanted) {
        return Err("the download is damaged, nothing was installed. Try again.".into());
    }
    println!("Unpacking");
    let status = system(dir, "tar.exe").args(["-xf", ZIP]).status();
    if !status.map_err(|e| format!("tar: {e}"))?.success() {
        return Err("could not unpack the download, nothing was installed".into());
    }
    Ok(())
}

fn download(dir: &Path, url: &str, name: &str) -> Result<()> {
    let status = system(dir, "curl.exe")
        .args(["-fL", "--retry", "3", "--progress-bar", "-o", name, url])
        .status()
        .map_err(|e| format!("curl: {e}. Mest needs Windows 10 or newer."))?;
    if status.success() { Ok(()) } else { Err(format!("could not download {url}")) }
}

/// A program that comes with Windows. It runs in `dir` and gets file names without folders, because
/// some of these programs cannot read every letter a user name may have.
fn system(dir: &Path, name: &str) -> Command {
    let root = env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let mut command = Command::new(Path::new(&root).join("System32").join(name));
    command.current_dir(dir);
    command
}

fn has_build_tools() -> bool {
    let Some(root) = env::var_os("ProgramFiles(x86)") else { return false };
    Command::new(Path::new(&root).join(r"Microsoft Visual Studio\Installer\vswhere.exe"))
        .args(["-latest", "-products", "*", "-property", "installationPath", "-requires"])
        .arg("Microsoft.VisualStudio.Component.VC.Tools.x86.x64")
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| !o.stdout.trim_ascii().is_empty())
}

fn build_tools(ask: bool) -> Result<()> {
    if has_build_tools() {
        return Ok(());
    }
    println!("\nOne thing is missing: Mest needs the C++ build tools from Microsoft, as Rust does.");
    if ask {
        println!("They take several GB. Visual Studio Community is free for personal use and");
        println!("open source: https://visualstudio.microsoft.com/license-terms/");
        println!("\n1) Open its installer now (just press Enter)\n2) I will do it later");
        if matches!(read_line().as_deref(), Some("" | "1")) {
            let dir = env::temp_dir().join(format!("mest-init-{}", std::process::id()));
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let result = visual_studio(&dir);
            let _ = fs::remove_dir_all(&dir);
            if result.is_ok() && has_build_tools() {
                println!("The C++ build tools are installed.");
                return Ok(());
            }
            println!("The C++ build tools were not installed.");
        }
    }
    println!("Install \"Desktop development with C++\" from");
    println!("https://visualstudio.microsoft.com/visual-cpp-build-tools/");
    Ok(())
}

fn visual_studio(dir: &Path) -> Result<()> {
    const NAME: &str = "vs_community.exe";
    download(dir, VISUAL_STUDIO, NAME)?;
    println!("Continue in the Visual Studio Installer window.");
    // Going through cmd lets Windows ask for administrator rights.
    system(dir, "cmd.exe")
        .args(["/c", NAME, "--wait", "--focusedUi", "--addProductLang", "En-us"])
        .args(["--add", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64"])
        .args(["--add", "Microsoft.VisualStudio.Component.Windows11SDK.22621"])
        .status()
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Reads a line. `None` means that there is nobody to answer.
fn read_line() -> Option<String> {
    let mut line = String::new();
    match io::stdin().read_line(&mut line) {
        Ok(n) if n > 0 => Some(line.trim().to_string()),
        _ => None,
    }
}

mod path {
    use std::ffi::c_void;
    use std::ptr::null_mut;

    const HKEY_CURRENT_USER: *mut c_void = 0x8000_0001_u32 as i32 as isize as *mut c_void;
    const KEY_READ_WRITE: u32 = 0x1 | 0x2;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const NOT_FOUND: i32 = 2;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(k: *mut c_void, n: *const u16, o: u32, a: u32, r: *mut *mut c_void) -> i32;
        fn RegQueryValueExW(
            k: *mut c_void,
            n: *const u16,
            r: *mut u32,
            t: *mut u32,
            d: *mut u8,
            l: *mut u32,
        ) -> i32;
        fn RegSetValueExW(k: *mut c_void, n: *const u16, r: u32, t: u32, d: *const u8, l: u32)
        -> i32;
        fn RegCloseKey(k: *mut c_void) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn SendMessageTimeoutW(
            w: *mut c_void,
            m: u32,
            wp: usize,
            lp: *const u16,
            f: u32,
            t: u32,
            r: *mut usize,
        ) -> isize;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// Adds a folder to the end of the user's PATH. Entries such as `%LOCALAPPDATA%` stay as they
    /// are, and nothing is written when the present value cannot be read.
    pub fn add(bin: &str) -> Result<(), String> {
        let (environment, name) = (wide("Environment"), wide("Path"));
        let mut key = null_mut();
        // SAFETY: the strings end with zero and `key` is a valid place for the handle.
        let code = unsafe {
            RegOpenKeyExW(HKEY_CURRENT_USER, environment.as_ptr(), 0, KEY_READ_WRITE, &mut key)
        };
        if code != 0 {
            return Err(format!("could not open the user's PATH (error {code})"));
        }
        let result = change(key, &name, bin);
        // SAFETY: `key` was opened above and is not used again.
        unsafe { RegCloseKey(key) };
        if result? {
            const HWND_BROADCAST: *mut c_void = 0xffff as *mut c_void;
            const WM_SETTINGCHANGE: u32 = 0x1a;
            const SMTO_ABORTIFHUNG: u32 = 2;
            // Tells running programs, so that new terminals see the change.
            // SAFETY: `environment` lives until the call returns.
            unsafe {
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SETTINGCHANGE,
                    0,
                    environment.as_ptr(),
                    SMTO_ABORTIFHUNG,
                    5000,
                    &mut 0,
                )
            };
        }
        Ok(())
    }

    fn change(key: *mut c_void, name: &[u16], bin: &str) -> Result<bool, String> {
        let (mut kind, mut size) = (0, 0);
        // SAFETY: a null buffer asks for the size only.
        let code = unsafe {
            RegQueryValueExW(key, name.as_ptr(), null_mut(), &mut kind, null_mut(), &mut size)
        };
        let mut old = Vec::new();
        if code == 0 {
            if kind != REG_SZ && kind != REG_EXPAND_SZ {
                return Err("the user's PATH is not text, it was left as it is".into());
            }
            old = vec![0u16; size.div_ceil(2) as usize];
            // SAFETY: `old` has room for `size` bytes.
            let code = unsafe {
                RegQueryValueExW(
                    key,
                    name.as_ptr(),
                    null_mut(),
                    null_mut(),
                    old.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if code != 0 {
                return Err(format!("could not read the user's PATH (error {code})"));
            }
            old.truncate(old.iter().position(|&c| c == 0).unwrap_or(old.len()));
        } else if code != NOT_FOUND {
            return Err(format!("could not read the user's PATH (error {code})"));
        }
        let text = String::from_utf16_lossy(&old);
        if text.split(';').any(|p| p.trim_end_matches('\\').eq_ignore_ascii_case(bin)) {
            return Ok(false);
        }
        if !old.is_empty() && old.last() != Some(&(b';' as u16)) {
            old.push(b';' as u16);
        }
        old.extend(wide(bin));
        // SAFETY: the pointer and the size describe the whole of `old`, which ends with zero.
        let code = unsafe {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_EXPAND_SZ,
                old.as_ptr().cast(),
                (old.len() * 2) as u32,
            )
        };
        if code == 0 { Ok(true) } else { Err(format!("could not change PATH (error {code})")) }
    }
}
