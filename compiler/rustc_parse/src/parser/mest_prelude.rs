#[allow(unused_imports)]
use __mest::*;

#[doc(hidden)]
#[allow(unused, unreachable_pub, dead_code_pub_in_binary, missing_docs)]
mod __mest {
    pub use ::std::cell::{Cell, RefCell};
    pub use ::std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
    pub use ::std::fs::{self, File};
    pub use ::std::io::{self, BufRead as _, Read as _, Write as _};
    pub use ::std::path::{Path, PathBuf};
    pub use ::std::rc::Rc;
    pub use ::std::sync::{Arc, Mutex, mpsc};
    pub use ::std::time::{Duration, Instant};
    pub use ::std::{env, thread};

    /// `Result<T>` accepts any error, so `?` always works.
    pub type Result<T = (), E = ::std::boxed::Box<dyn ::std::error::Error>> =
        ::std::result::Result<T, E>;

    /// The lines of a file, read one at a time, so its size does not matter.
    pub fn read_lines(path: impl AsRef<Path>) -> io::Result<io::Lines<io::BufReader<File>>> {
        let path = path.as_ref();
        match File::open(path) {
            Ok(file) => Ok(io::BufRead::lines(io::BufReader::with_capacity(64 * 1024, file))),
            Err(e) => Err(io::Error::new(e.kind(), ::std::format!("{}: {e}", path.display()))),
        }
    }

    /// Asks a question on the terminal and returns the answer without the line end.
    pub fn input(question: &str) -> io::Result<String> {
        ::std::print!("{question}");
        io::Write::flush(&mut io::stdout())?;
        let mut answer = String::new();
        if io::stdin().read_line(&mut answer)? == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "no more input"));
        }
        answer.truncate(answer.trim_end_matches(['\r', '\n']).len());
        Ok(answer)
    }

    /// The arguments given to the program.
    pub fn args() -> Vec<String> {
        env::args().skip(1).collect()
    }
}
