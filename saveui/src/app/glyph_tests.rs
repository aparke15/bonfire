//! The app's own text has to draw with the fonts compiled into it: a
//! character none of them has is left to whatever fonts the system has (see
//! [`crate::fonts`]), and shows as an empty box on a machine without one.
//! This reads the app's source and fails on such a character in a string or
//! `char` literal. For a symbol the fonts lack, paint a glyph with
//! [`crate::icons`] or use words.
//!
//! The test's window has the compiled-in fonts only, which is the point: on
//! a machine with a font for the symbol, the real window would draw it.

use super::window_tests::Window;
use eframe::egui::FontId;
use std::{
    fs,
    path::{Path, PathBuf},
};

/// A character in a string or `char` literal, and the line it is on.
#[derive(Debug, PartialEq)]
struct Found {
    line: usize,
    character: char,
}

/// The characters outside ASCII in the string and `char` literals of Rust
/// `source`. Comments are skipped, and `\u{…}` escapes are read as the
/// character they stand for.
fn literal_characters(source: &str) -> Vec<Found> {
    let chars: Vec<char> = source.chars().collect();
    let mut found = Vec::new();
    let mut line = 1;
    let mut i = 0;
    // Reads a literal's body from `i` up to `end`, which says where it stops.
    let body = |i: &mut usize,
                line: &mut usize,
                found: &mut Vec<Found>,
                escapes: bool,
                end: &dyn Fn(usize) -> Option<usize>| {
        while *i < chars.len() {
            if let Some(after) = end(*i) {
                *i = after;
                return;
            }
            let mut character = chars[*i];
            *i += 1;
            if escapes && character == '\\' {
                let escaped = chars.get(*i).copied();
                *i += 1;
                if escaped == Some('\n') {
                    *line += 1;
                }
                if escaped != Some('u') {
                    continue;
                }
                let digits: String = chars[*i..]
                    .iter()
                    .skip(1)
                    .take_while(|c| **c != '}')
                    .filter(|c| **c != '_')
                    .collect();
                *i += chars[*i..].iter().take_while(|c| **c != '}').count() + 1;
                let Some(unescaped) = u32::from_str_radix(&digits, 16)
                    .ok()
                    .and_then(char::from_u32)
                else {
                    continue;
                };
                character = unescaped;
            }
            if character == '\n' {
                *line += 1;
            } else if !character.is_ascii() {
                found.push(Found {
                    line: *line,
                    character,
                });
            }
        }
    };
    while i < chars.len() {
        let at = |offset: usize| chars.get(i + offset).copied();
        match chars[i] {
            '\n' => {
                line += 1;
                i += 1;
            }
            '/' if at(1) == Some('/') => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if at(1) == Some('*') => {
                let mut depth = 0;
                while i < chars.len() {
                    match (chars[i], chars.get(i + 1)) {
                        ('/', Some('*')) => {
                            depth += 1;
                            i += 2;
                        }
                        ('*', Some('/')) => {
                            depth -= 1;
                            i += 2;
                            if depth == 0 {
                                break;
                            }
                        }
                        (c, _) => {
                            line += usize::from(c == '\n');
                            i += 1;
                        }
                    }
                }
            }
            '"' => {
                i += 1;
                body(&mut i, &mut line, &mut found, true, &|i| {
                    (chars[i] == '"').then_some(i + 1)
                });
            }
            // A raw string, unless the `r` is part of an identifier.
            'r' if !chars[..i]
                .iter()
                .rev()
                .find(|c| **c != 'b')
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
                && chars[i + 1..].iter().find(|c| **c != '#') == Some(&'"') =>
            {
                let hashes = chars[i + 1..].iter().take_while(|c| **c == '#').count();
                i += hashes + 2;
                body(&mut i, &mut line, &mut found, false, &|i| {
                    let closes = chars[i] == '"'
                        && chars[i + 1..]
                            .iter()
                            .take(hashes)
                            .filter(|c| **c == '#')
                            .count()
                            == hashes;
                    closes.then_some(i + 1 + hashes)
                });
            }
            // A `char` literal: a lifetime has no closing quote.
            '\'' if at(1) == Some('\\') || (at(1) != Some('\'') && at(2) == Some('\'')) => {
                i += 1;
                let start = i;
                body(&mut i, &mut line, &mut found, true, &|i| {
                    (chars[i] == '\'' && i > start).then_some(i + 1)
                });
            }
            _ => i += 1,
        }
    }
    found
}

fn rust_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
}

#[test]
fn literal_characters_reads_literals_and_skips_comments() {
    let source = concat!(
        "// caf\u{e9} in a comment\n",
        "/* and \u{e9} /* nested \u{e9} */ here */\n",
        "fn f<'a>(x: &'a str) -> (char, &'a str) {\n",
        "    let _ = ('\"', '\\'', \"a \\\" \u{e0}\");\n",
        "    let _ = r#\"raw \"\u{e8}\" // not a comment \u{e7}\"#;\n",
        "    ('\u{ea}', \"\\u{2192} https://x\") // \u{e9}\n",
        "}\n",
    );
    let found: Vec<_> = literal_characters(source)
        .into_iter()
        .map(|found| (found.line, found.character))
        .collect();
    assert_eq!(
        found,
        [
            (4, '\u{e0}'),
            (5, '\u{e8}'),
            (5, '\u{e7}'),
            (6, '\u{ea}'),
            (6, '\u{2192}')
        ]
    );
}

/// If the test's window took fonts from the system, the test below would
/// pass wherever one of them has the symbol. Both of these are in fonts that
/// come with Windows and with most Linux desktops, and in none of the app's.
#[test]
fn the_tests_window_has_only_the_apps_own_fonts() {
    let (window, _) = Window::open();
    let font = FontId::proportional(14.0);
    for character in ['\u{2715}', '\u{9a0e}'] {
        assert!(
            !window
                .ctx()
                .fonts_mut(|fonts| fonts.has_glyph(&font, character)),
            "{character:?} came from a font of this machine"
        );
    }
}

#[test]
fn the_fonts_have_every_character_in_the_apps_own_text() {
    let (window, _) = Window::open();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&src, &mut files);
    files.sort();
    assert!(files.len() > 20, "found only {files:?}");

    let font = FontId::proportional(14.0);
    let mut missing = Vec::new();
    for file in &files {
        // Characters these two look fonts up for, and never draw.
        if file.ends_with("glyph_tests.rs") || file.ends_with("fonts.rs") {
            continue;
        }
        let source = fs::read_to_string(file).unwrap();
        for Found { line, character } in literal_characters(&source) {
            if !window
                .ctx()
                .fonts_mut(|fonts| fonts.has_glyph(&font, character))
            {
                missing.push(format!(
                    "{}:{line}: {character:?} (U+{:04X})",
                    file.strip_prefix(&src).unwrap().display(),
                    u32::from(character)
                ));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "the window's fonts have no glyph for these, so they would show as \
         empty boxes; paint one with `icons` or use words:\n{}",
        missing.join("\n")
    );
}
