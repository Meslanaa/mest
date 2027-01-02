//! Mest's allocator: a process that ends while other threads allocate must not wait for a lock that
//! a stopped thread still holds.
//@ run-pass
//@ edition: 2021
//@ needs-threads
//@ needs-subprocess
//@ only-windows

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, thread};

fn child(how: &str) {
    for i in 0..16u64 {
        thread::spawn(move || {
            let mut r = i + 1;
            loop {
                let mut blocks = Vec::new();
                for _ in 0..3000 {
                    r = r.wrapping_mul(6364136223846793005).wrapping_add(1);
                    blocks.push(vec![0u8; 1 + (r >> 40) as usize % 1900]);
                }
            }
        });
    }
    thread::sleep(Duration::from_millis(15));
    if how == "exit" {
        std::process::exit(0);
    }
}

fn main() {
    if let Some(how) = env::args().nth(1) {
        return child(&how);
    }
    for how in ["exit", "return"] {
        for _ in 0..30 {
            let mut process = Command::new(env::current_exe().unwrap())
                .arg(how)
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            let start = Instant::now();
            while process.try_wait().unwrap().is_none() {
                if start.elapsed() > Duration::from_secs(30) {
                    process.kill().unwrap();
                    panic!("the process did not end after `{how}`");
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}
