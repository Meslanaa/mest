#[cfg(feature = "count")]
#[path = "../../count.rs"]
mod count;

use std::collections::HashMap;

// Reads text from stdin and prints the ten most frequent words.
fn main() {
    let text = std::io::read_to_string(std::io::stdin()).expect("could not read input");
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for word in text.split_whitespace() {
        *counts.entry(word).or_default() += 1;
    }
    let mut words: Vec<_> = counts.into_iter().collect();
    words.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    for (word, n) in words.iter().take(10) {
        println!("{n:>6} {word}");
    }
}
