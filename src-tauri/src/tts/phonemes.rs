//! Kōrero 1.54 (D-017): English text to Kokoro phonemes, and phonemes to chunks.
//!
//! `misaki-rs` (MIT, dictionaries from misaki, Apache-2.0) does the work, built
//! WITHOUT its `espeak` feature: espeak-ng is GPL-3 and must not enter the
//! release. Words its dictionaries do not know come to `PlainRules`, a small
//! Kōrero spelling-to-sound guesser, so a name is said roughly rather than
//! dropped in silence.

use std::sync::{Mutex, OnceLock};

use misaki_rs::fallback::FallbackError;
use misaki_rs::{Fallback, Language, G2P};

/// The longest token run Kokoro takes in one go (512 less the two pads).
pub const MAX_TOKENS: usize = 510;
/// Chunks are packed up to this many tokens, leaving room below the limit.
pub const CHUNK_TOKENS: usize = 400;

fn g2p_for(british: bool) -> &'static Mutex<G2P> {
    static GB: OnceLock<Mutex<G2P>> = OnceLock::new();
    static US: OnceLock<Mutex<G2P>> = OnceLock::new();
    let cell = if british { &GB } else { &US };
    cell.get_or_init(|| {
        let lang = if british { Language::EnglishGB } else { Language::EnglishUS };
        let mut g = G2P::with_fallback(lang, Some(Box::new(PlainRules { british })));
        // An unknown word must never reach the model as "❓" (not in its vocabulary).
        g.unk = String::new();
        Mutex::new(g)
    })
}

/// Macrons and other accents to plain letters, so "Kōrero" is looked up as "Korero".
/// (Te reo pronunciation is out of scope by Nic's decision, 28 Nov 2026.)
pub fn plain_letters(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            'ā' | 'à' | 'á' | 'â' | 'ä' | 'å' => 'a',
            'Ā' | 'À' | 'Á' | 'Â' | 'Ä' | 'Å' => 'A',
            'ē' | 'è' | 'é' | 'ê' | 'ë' => 'e',
            'Ē' | 'È' | 'É' | 'Ê' | 'Ë' => 'E',
            'ī' | 'ì' | 'í' | 'î' | 'ï' => 'i',
            'Ī' | 'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
            'ō' | 'ò' | 'ó' | 'ô' | 'ö' => 'o',
            'Ō' | 'Ò' | 'Ó' | 'Ô' | 'Ö' => 'O',
            'ū' | 'ù' | 'ú' | 'û' | 'ü' => 'u',
            'Ū' | 'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
            'ñ' => 'n',
            'Ñ' => 'N',
            'ç' => 'c',
            'Ç' => 'C',
            '\u{2019}' | '\u{2018}' => '\'',
            other => other,
        })
        .collect()
}

/// One sentence of text to its phoneme string (misaki symbols).
pub fn phonemize(sentence: &str, british: bool) -> Result<String, String> {
    let text = plain_letters(sentence);
    let g = g2p_for(british).lock().map_err(|_| "phonemiser lock poisoned".to_string())?;
    let (ps, _) = g.g2p(&text).map_err(|e| format!("Could not turn the text into sounds: {e}"))?;
    Ok(ps.trim().to_string())
}

/// Split text into sentences: after . ! ? … followed by space, and at line breaks.
/// Never drops text: joining the pieces with spaces gives every word back.
pub fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = text.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == '\n' || c == '\r' {
            push_piece(&mut out, &mut cur);
            continue;
        }
        cur.push(c);
        let end_mark = matches!(c, '.' | '!' | '?' | '…');
        let next_space = chars.get(i + 1).map(|n| n.is_whitespace()).unwrap_or(true);
        if end_mark && next_space {
            push_piece(&mut out, &mut cur);
        }
    }
    push_piece(&mut out, &mut cur);
    out
}

fn push_piece(out: &mut Vec<String>, cur: &mut String) {
    let t = cur.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
    cur.clear();
}

/// Pack phoneme strings (one per sentence) into chunks of at most `limit` tokens,
/// keeping sentences whole where they fit, and splitting an over-long one at spaces.
/// `count` gives the token count of a string (the vocabulary decides what counts).
pub fn pack(phoneme_sentences: &[String], limit: usize, count: &dyn Fn(&str) -> usize) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    let mut cur = String::new();
    for s in phoneme_sentences {
        let pieces = if count(s) > limit { split_long(s, limit, count) } else { vec![s.clone()] };
        for p in pieces {
            let joined = if cur.is_empty() { p.clone() } else { format!("{cur} {p}") };
            if count(&joined) <= limit {
                cur = joined;
            } else {
                if !cur.is_empty() {
                    chunks.push(std::mem::take(&mut cur));
                }
                cur = p;
            }
        }
    }
    if !cur.is_empty() {
        chunks.push(cur);
    }
    chunks
}

fn split_long(s: &str, limit: usize, count: &dyn Fn(&str) -> usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for w in s.split(' ').filter(|w| !w.is_empty()) {
        let joined = if cur.is_empty() { w.to_string() } else { format!("{cur} {w}") };
        if count(&joined) <= limit || cur.is_empty() {
            cur = joined;
        } else {
            out.push(std::mem::take(&mut cur));
            cur = w.to_string();
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    // A single "word" longer than the limit (no spaces): cut it by characters.
    out.into_iter()
        .flat_map(|p| {
            if count(&p) <= limit {
                vec![p]
            } else {
                let cs: Vec<char> = p.chars().collect();
                cs.chunks(limit).map(|c| c.iter().collect::<String>()).collect()
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Words the dictionaries do not know.

/// A plain spelling-to-sound guess for unknown words (names, places, coined words).
/// Deliberately simple: it is only reached when the dictionaries and misaki's own
/// rules (plurals, -ed, -ing, numbers, capitals) have nothing.
pub struct PlainRules {
    pub british: bool,
}

impl Fallback for PlainRules {
    fn phonemize(&self, word: &str) -> Result<String, FallbackError> {
        let p = guess(word, self.british);
        if p.is_empty() {
            Err(FallbackError::NoPhonemes { word: word.to_string() })
        } else {
            Ok(p)
        }
    }
}

const VOWEL_SOUNDS: &str = "æɛɪɒɑʌiuWQOAYIəɔɜɚʊ";

fn letter_name(c: char, british: bool) -> &'static str {
    match c.to_ascii_lowercase() {
        'a' => "ˈA",
        'b' => "bˈi",
        'c' => "sˈi",
        'd' => "dˈi",
        'e' => "ˈi",
        'f' => "ˈɛf",
        'g' => "ʤˈi",
        'h' => "ˈAʧ",
        'i' => "ˈI",
        'j' => "ʤˈA",
        'k' => "kˈA",
        'l' => "ˈɛl",
        'm' => "ˈɛm",
        'n' => "ˈɛn",
        'o' => if british { "ˈQ" } else { "ˈO" },
        'p' => "pˈi",
        'q' => "kjˈu",
        'r' => if british { "ˈɑː" } else { "ˈɑɹ" },
        's' => "ˈɛs",
        't' => "tˈi",
        'u' => "jˈu",
        'v' => "vˈi",
        'w' => "dˈʌbəljˌu",
        'x' => "ˈɛks",
        'y' => "wˈI",
        'z' => if british { "zˈɛd" } else { "zˈi" },
        _ => "",
    }
}

/// Guess the sounds of one word. Capitals-only words of up to six letters are
/// spelt out ("NZTA"); everything else goes through a few English spelling rules.
pub fn guess(word: &str, british: bool) -> String {
    let w: String = plain_letters(word).chars().filter(|c| c.is_ascii_alphabetic()).collect();
    if w.is_empty() {
        return String::new();
    }
    let all_caps = w.chars().all(|c| c.is_ascii_uppercase());
    if all_caps && (2..=6).contains(&w.len()) {
        return w.chars().map(|c| letter_name(c, british)).collect::<Vec<_>>().join(" ");
    }
    let mut s = w.to_ascii_lowercase();
    // Silent final e after a consonant ("Tane" -> "tan"), when the word is long enough.
    if s.len() > 3 && s.ends_with('e') {
        let b = s.as_bytes();
        if !b"aeiou".contains(&b[b.len() - 2]) {
            s.pop();
        }
    }
    let rules: &[(&str, &str)] = &[
        ("tion", "ʃən"),
        ("sion", "ʒən"),
        ("igh", "I"),
        ("tch", "ʧ"),
        ("dge", "ʤ"),
        ("ch", "ʧ"),
        ("sh", "ʃ"),
        ("th", "θ"),
        ("ph", "f"),
        ("wh", "w"),
        ("ck", "k"),
        ("ng", "ŋ"),
        ("qu", "kw"),
        ("ee", "i"),
        ("ea", "i"),
        ("oo", "u"),
        ("ou", "W"),
        ("ow", if british { "Q" } else { "O" }),
        ("oa", if british { "Q" } else { "O" }),
        ("ai", "A"),
        ("ay", "A"),
        ("ei", "A"),
        ("ey", "A"),
        ("oi", "Y"),
        ("oy", "Y"),
        ("au", "ɔ"),
        ("aw", "ɔ"),
        ("ar", if british { "ɑː" } else { "ɑɹ" }),
        ("or", if british { "ɔː" } else { "ɔɹ" }),
        ("er", if british { "ɜː" } else { "ɜɹ" }),
        ("ir", if british { "ɜː" } else { "ɜɹ" }),
        ("ur", if british { "ɜː" } else { "ɜɹ" }),
    ];
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut last: Option<char> = None;
    'outer: while i < chars.len() {
        for (from, to) in rules {
            let n = from.chars().count();
            if i + n <= chars.len() && chars[i..i + n].iter().collect::<String>() == *from {
                out.push_str(to);
                i += n;
                last = None;
                continue 'outer;
            }
        }
        let c = chars[i];
        // Doubled consonants sound once ("Hamm" -> "ham").
        if Some(c) == last && !"aeiou".contains(c) {
            i += 1;
            continue;
        }
        let next = chars.get(i + 1).copied();
        let sound: &str = match c {
            'a' => "æ",
            'e' => "ɛ",
            'i' => "ɪ",
            'o' => if british { "ɒ" } else { "ɑ" },
            'u' => "ʌ",
            'y' => if i + 1 == chars.len() { "i" } else if i == 0 { "j" } else { "ɪ" },
            'c' => if matches!(next, Some('e' | 'i' | 'y')) { "s" } else { "k" },
            'g' => "ɡ",
            'j' => "ʤ",
            'r' => "ɹ",
            'x' => "ks",
            'q' => "k",
            'b' => "b",
            'd' => "d",
            'f' => "f",
            'h' => "h",
            'k' => "k",
            'l' => "l",
            'm' => "m",
            'n' => "n",
            'p' => "p",
            's' => "s",
            't' => "t",
            'v' => "v",
            'w' => "w",
            'z' => "z",
            _ => "",
        };
        out.push_str(sound);
        last = Some(c);
        i += 1;
    }
    // Primary stress before the first vowel sound.
    match out.char_indices().find(|(_, c)| VOWEL_SOUNDS.contains(*c)) {
        Some((at, _)) => {
            out.insert(at, 'ˈ');
            out
        }
        None => out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> usize {
        s.chars().count()
    }

    #[test]
    fn sentences_keep_every_word() {
        let t = "Harbour Rescue Trust met on Tuesday. The budget is $4.2 million!\nNext steps: confirm the date… then report.";
        let parts = sentences(t);
        assert_eq!(parts.len(), 4, "{parts:?}");
        let rejoined: Vec<&str> = parts.iter().flat_map(|p| p.split_whitespace()).collect();
        let original: Vec<&str> = t.split_whitespace().collect();
        assert_eq!(rejoined, original);
    }

    #[test]
    fn a_decimal_point_does_not_end_a_sentence() {
        assert_eq!(sentences("It costs 4.2 million. Done.").len(), 2);
    }

    #[test]
    fn packing_never_exceeds_the_limit_or_loses_text() {
        let long = "ab ".repeat(300); // 900 chars, one "sentence"
        let input = vec!["short one.".to_string(), long.trim().to_string(), "tail.".to_string()];
        let chunks = pack(&input, 100, &chars);
        assert!(chunks.iter().all(|c| chars(c) <= 100), "{chunks:?}");
        let words_in: usize = input.iter().map(|s| s.split_whitespace().count()).sum();
        let words_out: usize = chunks.iter().map(|s| s.split_whitespace().count()).sum();
        assert_eq!(words_in, words_out);
    }

    #[test]
    fn a_word_longer_than_the_limit_is_cut_not_dropped() {
        let w = "x".repeat(250);
        let chunks = pack(&[w.clone()], 100, &chars);
        assert_eq!(chunks.concat(), w);
        assert!(chunks.iter().all(|c| chars(c) <= 100));
    }

    #[test]
    fn macrons_become_plain_letters() {
        assert_eq!(plain_letters("Kōrero whānau Māori"), "Korero whanau Maori");
    }

    #[test]
    fn capitals_are_spelt_out() {
        let p = guess("NZTA", true);
        assert_eq!(p.split(' ').count(), 4, "{p}");
        assert!(p.contains("zˈɛd"), "British zed: {p}");
        assert!(guess("NZTA", false).contains("zˈi"));
    }

    #[test]
    fn unknown_words_get_sounds_and_one_stress() {
        for w in ["Johnsonville", "Kapiti", "Tawa", "Paekakariki", "Zorblax"] {
            let p = guess(w, true);
            assert!(!p.is_empty(), "{w}");
            assert_eq!(p.matches('ˈ').count(), 1, "{w}: {p}");
        }
        assert_eq!(guess("123", true), "");
    }

    #[test]
    fn known_words_come_from_the_dictionary() {
        let p = phonemize("Harbour Rescue Trust met on Tuesday.", true).unwrap();
        assert!(!p.is_empty());
        assert!(!p.contains('❓'), "{p}");
        // Numbers are said, not dropped.
        let n = phonemize("It costs 42 dollars.", true).unwrap();
        assert!(n.split_whitespace().count() >= 4, "{n}");
    }
}
