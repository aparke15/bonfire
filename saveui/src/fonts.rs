//! The system's fonts, for text the app's own can't draw.
//!
//! The fonts compiled in (Ubuntu-Light, Hack and egui's icons) cover Latin,
//! Greek and Cyrillic. A character's name, a label or a folder can be in any
//! script, and showed as empty boxes. With [`add_system`], egui asks for an
//! installed font the first time it meets a character none of its fonts has.
//!
//! A font found this way goes to the end of the list. A character the app's
//! fonts have is always drawn by them, so the app's own text looks the same
//! on every machine. The tests draw without the system's fonts, the glyph
//! test (`app/glyph_tests.rs`) above all: with them it would pass a symbol
//! that is a box on the next machine.
//!
//! # Which font
//!
//! [`SystemFontProvider`] asks DirectWrite on Windows and fontconfig on
//! Linux which font the system uses for the character's script in the
//! system's language. Chinese, Japanese and Korean share their Chinese
//! characters and draw them differently, so for those the language decides:
//! a Japanese system gets a Japanese font for 直, a Chinese one a Chinese
//! font, and any other system whichever the system prefers (on Windows, the
//! Japanese one).
//!
//! egui tries the fonts it already found before it asks for another, in the
//! order they were found. Kana always gets a Japanese font, so on a Chinese
//! system one Japanese name would put the Japanese font first, and Chinese
//! text after it would be drawn half by one font and half by the other.
//! [`HanFontFirst`] avoids that: kana, Hangul and East Asian punctuation
//! are offered the font for Chinese characters first.
//!
//! What stays a matter of order: text in a second of these languages uses
//! the first one's font for every character it has. On an English system
//! that showed a Korean name first, a Japanese name's kanji are drawn by the
//! Korean font.

use eframe::egui::{self, FallbackRequest, FontInsert, FontProvider};
use egui_system_font_provider::SystemFontProvider;
use std::sync::{Arc, LazyLock, OnceLock};

/// Lets `ctx` draw characters the app's fonts lack with the system's. For
/// each egui context that draws text from the player or a save.
///
/// It costs nothing until such a character is drawn. The first one has the
/// system's fonts listed, which takes a few milliseconds, and each font
/// found has its file mapped into memory, not read. Where nothing is found
/// (no installed font has the character, or Linux has no fontconfig) the
/// character is a box, as it was.
pub fn add_system(ctx: &egui::Context) {
    // One list of fonts for the whole app: the window, each window after the
    // first on Linux, and the overlay.
    static SYSTEM: LazyLock<Arc<OnDemand>> = LazyLock::new(Arc::default);
    ctx.add_font_provider(Arc::new(HanFontFirst(SYSTEM.clone())));
    ctx.add_font_provider(SYSTEM.clone());
}

/// The system's fonts, not looked at until a character needs one.
#[derive(Default)]
struct OnDemand(OnceLock<SystemFontProvider>);

impl FontProvider for OnDemand {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        self.0
            .get_or_init(SystemFontProvider::new)
            .font_for(request)
    }
}

/// Answers for a character written alongside Chinese characters with the
/// font `fonts` has for Chinese characters. egui uses it if it has the
/// character, and otherwise asks the next provider.
///
/// This also finds East Asian punctuation, such as 「 and ！, which belongs
/// to no script and which the system has no font for when asked by itself.
/// egui asks once for each character, so without this a label starting with
/// one kept a box in its place.
struct HanFontFirst<P>(Arc<P>);

impl<P: FontProvider> FontProvider for HanFontFirst<P> {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let character = request.cluster.chars().next()?;
        if !written_with_han(character) {
            return None;
        }
        self.0.font_for(&FallbackRequest {
            cluster: "\u{4e00}",
            family: request.family,
        })
    }
}

/// Whether `character` is kana, Hangul, Bopomofo or East Asian punctuation:
/// what Chinese, Japanese and Korean write next to Chinese characters.
/// Chinese characters themselves are not, since the system is asked for
/// those directly.
fn written_with_han(character: char) -> bool {
    matches!(
        u32::from(character),
        0x1100..=0x11FF // Hangul Jamo
        | 0x3000..=0x303F // CJK Symbols and Punctuation
        | 0x3040..=0x30FF // Hiragana, Katakana
        | 0x3100..=0x312F // Bopomofo
        | 0x3130..=0x318F // Hangul Compatibility Jamo
        | 0x31A0..=0x31BF // Bopomofo Extended
        | 0x31F0..=0x31FF // Katakana Phonetic Extensions
        | 0x3200..=0x33FF // Enclosed CJK Letters, CJK Compatibility
        | 0xAC00..=0xD7AF // Hangul Syllables
        | 0xFE30..=0xFE4F // CJK Compatibility Forms
        | 0xFF00..=0xFFEF // Halfwidth and Fullwidth Forms
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{FontData, FontFamily};
    use std::sync::Mutex;

    /// The characters `HanFontFirst` asked the system's fonts about, for
    /// each of `characters` in turn.
    fn asked_for(characters: &str) -> Vec<String> {
        let asked = Mutex::new(Vec::new());
        let fonts = HanFontFirst(Arc::new(|request: &FallbackRequest<'_>| {
            asked.lock().unwrap().push(request.cluster.to_owned());
            Some(FontInsert::new("found", FontData::from_static(&[]), vec![]))
        }));
        for character in characters.chars() {
            let cluster = character.to_string();
            let found = fonts.font_for(&FallbackRequest {
                cluster: &cluster,
                family: &FontFamily::Proportional,
            });
            let asked = asked.lock().unwrap();
            assert_eq!(found.is_some(), asked.last().is_some(), "{character}");
        }
        asked.into_inner().unwrap()
    }

    #[test]
    fn kana_hangul_and_east_asian_punctuation_get_the_font_for_chinese_characters() {
        // Hiragana, katakana, Hangul, Bopomofo, 「, a fullwidth ！ and a
        // halfwidth katakana.
        let characters = "\u{306e}\u{30ab}\u{d55c}\u{3105}\u{300c}\u{ff01}\u{ff76}";
        let asked = asked_for(characters);
        assert_eq!(asked, vec!["\u{4e00}"; characters.chars().count()]);
    }

    /// Nothing else in the tests reaches DirectWrite or fontconfig: they
    /// draw with the app's own fonts. This asks the system for real, since
    /// a crash there would take the app down the first time such a name is
    /// shown. Which fonts a machine has is its own business, so it only has
    /// to answer, and says what it found. That goes straight to the standard
    /// error, which a passing test's `eprintln!` doesn't reach.
    #[test]
    fn the_system_answers_when_asked_for_a_font() {
        use std::io::Write;
        let system = Arc::new(OnDemand::default());
        let han_first = HanFontFirst(system.clone());
        let mut found = String::from("system fonts found:\n");
        // A Chinese character, kana, Hangul, an East Asian bracket, Thai and
        // an emoji.
        for character in "\u{9a0e}\u{306e}\u{d55c}\u{300c}\u{e01}\u{1f525}".chars() {
            let cluster = character.to_string();
            let request = FallbackRequest {
                cluster: &cluster,
                family: &FontFamily::Proportional,
            };
            let name = |font: Option<FontInsert>| font.map_or("nothing".into(), |font| font.name);
            found += &format!(
                "  U+{:04X}: {}; as written with Chinese characters: {}\n",
                u32::from(character),
                name(system.font_for(&request)),
                name(han_first.font_for(&request)),
            );
        }
        std::io::stderr().write_all(found.as_bytes()).unwrap();
    }

    #[test]
    fn other_characters_are_left_to_the_system() {
        // Latin, Cyrillic, Thai, Arabic, an arrow, an emoji, and Chinese
        // characters themselves.
        let asked = asked_for("a\u{462}\u{e01}\u{645}\u{2192}\u{1f525}\u{9a0e}\u{8fd9}");
        assert_eq!(asked, Vec::<String>::new());
    }
}
