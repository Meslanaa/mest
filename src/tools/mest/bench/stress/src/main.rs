//! Large-scale loads. Usage: stress <game|data|threads|sort|text> ; prints one result line.
use std::collections::HashMap;
use std::fmt::Write;
use std::hint::black_box;
use std::sync::{Arc, Barrier, atomic::{AtomicU64, Ordering}, mpsc};
use std::thread;
use std::time::{Duration, Instant};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> isize;
    fn SetProcessWorkingSetSize(p: isize, min: usize, max: usize) -> i32;
}
/// Hands memory back to Windows while running. TRIM=1 calls it every two seconds of play,
/// to show why a game must not do this.
#[cfg(windows)]
fn trim() { unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) }; }

#[cfg(not(windows))]
fn trim() {}

struct Entity { pos: [f32; 3], name: String, items: Vec<u32> }

/// 60 fps game: 6 workers over a 600 MB world, objects spawned and freed every frame.
fn game() {
    let (frames, workers) = (900, 6);
    let barrier = Arc::new(Barrier::new(workers + 1));
    let sum = Arc::new(AtomicU64::new(0));
    let trimming = std::env::var_os("TRIM").is_some();
    let pool: Vec<_> = (0..workers).map(|w| {
        let (barrier, sum) = (barrier.clone(), sum.clone());
        thread::spawn(move || {
            let mut r = Rng(w as u64 + 1);
            let mut assets: Vec<Vec<u8>> = (0..100).map(|i| vec![i as u8; 1 << 20]).collect();
            let mut live: Vec<Entity> = Vec::new();
            barrier.wait();
            for _ in 0..frames {
                barrier.wait();
                for _ in 0..2000 {
                    let n = r.next();
                    live.push(Entity { pos: [n as f32; 3], name: format!("npc{}", n % 1000), items: vec![1; (n % 60) as usize] });
                }
                while live.len() > 20_000 { let i = r.next() as usize % live.len(); live.swap_remove(i); }
                let mut t = 0u64;
                for e in &mut live { e.pos[0] += 1.0; t += e.items.iter().map(|x| u64::from(*x)).sum::<u64>() + e.name.len() as u64; }
                for a in &mut assets { let i = r.next() as usize % a.len(); a[i] ^= 1; t += u64::from(a[i / 2]); }
                sum.fetch_add(t, Ordering::Relaxed);
                barrier.wait();
            }
        })
    }).collect();
    barrier.wait();
    let mut ms = Vec::new();
    for f in 0..frames {
        let start = Instant::now();
        barrier.wait();
        barrier.wait();
        if trimming && f % 120 == 119 { trim(); }
        let spent = start.elapsed();
        ms.push(spent.as_secs_f64() * 1e3);
        if let Some(left) = Duration::from_micros(16_667).checked_sub(spent) { thread::sleep(left); }
    }
    for p in pool { p.join().unwrap(); }
    ms.sort_by(f64::total_cmp);
    let late = ms.iter().filter(|m| **m > 16.667).count();
    println!("sum={} frame p50 {:.2} ms, p99 {:.2} ms, worst {:.2} ms, late {late}/{frames}", sum.load(Ordering::Relaxed), ms[frames / 2], ms[frames * 99 / 100], ms[frames - 1]);
}

/// 2 GB of data plus a 10 million entry map.
fn data() {
    let start = Instant::now();
    let mut v: Vec<u64> = Vec::new();
    let mut r = Rng(7);
    for _ in 0..250_000_000 { v.push(r.next()); }
    let total = v.iter().fold(0u64, |a, b| a.wrapping_add(*b));
    drop(v);
    let mut m: HashMap<u64, u64> = HashMap::new();
    for i in 0..10_000_000 { *m.entry(r.next() % 8_000_000).or_default() += i; }
    let k = m.values().fold(0u64, |a, b| a.wrapping_add(*b));
    println!("sum={total} {k} time {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
}

fn threads() {
    let start = Instant::now();
    let (tx, rx) = mpsc::channel();
    let hs: Vec<_> = (0..1000u64).map(|i| {
        let tx = tx.clone();
        thread::spawn(move || {
            for j in 0..2000 { tx.send(vec![i, j]).unwrap(); }
            assert!(std::panic::catch_unwind(|| if i == 1 { std::panic::resume_unwind(Box::new(1)) }).is_err() == (i == 1));
        })
    }).collect();
    drop(tx);
    let sum: u64 = rx.iter().map(|v| v[0] * v[1]).sum();
    for h in hs { h.join().unwrap(); }
    println!("sum={sum} time {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
}

fn sort() {
    let mut r = Rng(3);
    let base: Vec<u64> = (0..20_000_000).map(|_| r.next()).collect();
    let mut words: Vec<String> = base[..2_000_000].iter().map(|n| format!("{n:x}")).collect();
    let mut a = base.clone();
    let start = Instant::now();
    a.sort();
    words.sort();
    let mut b = base;
    b.sort_unstable();
    println!("sum={} {} time {:.0} ms", a[1000] ^ b[77], words[5], start.elapsed().as_secs_f64() * 1e3);
}

/// Formatting, parsing and UTF-8, where library code dominates.
fn text() {
    let start = Instant::now();
    let mut s = String::new();
    for i in 0..5_000_000u64 { writeln!(s, "{i} {:.3} öğe-{i:x}", i as f64 / 7.0).unwrap(); }
    let (mut n, mut f, mut c) = (0u64, 0.0f64, 0usize);
    for l in s.lines() {
        let mut p = l.split(' ');
        n += p.next().unwrap().parse::<u64>().unwrap();
        f += p.next().unwrap().parse::<f64>().unwrap();
        c += p.next().unwrap().chars().filter(|c| c.is_alphabetic()).count();
    }
    black_box(s.replace("öğe", "item").to_uppercase().len());
    println!("sum={n} {f:.1} {c} time {:.0} ms", start.elapsed().as_secs_f64() * 1e3);
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("game") => game(),
        Some("data") => data(),
        Some("threads") => threads(),
        Some("sort") => sort(),
        Some("text") => text(),
        _ => eprintln!("game|data|threads|sort|text"),
    }
}
