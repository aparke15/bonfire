//! Byte patterns with wildcards ("array of bytes" scans), which find the
//! game's code that refers to its global variables. The addresses of those
//! globals change with every game patch; the code around them rarely does.

/// Bytes to look for; `None` matches any byte.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pattern {
    bytes: Vec<Option<u8>>,
    /// The longest run of fixed bytes, searched for first, and where it
    /// starts in the pattern.
    anchor: (usize, Vec<u8>),
}

impl Pattern {
    /// Parses hex bytes separated by spaces, `??` (or `?`) for any byte.
    /// Panics on anything else: the patterns are constants, and a test
    /// parses every one.
    pub fn parse(text: &str) -> Self {
        let bytes = text
            .split_whitespace()
            .map(|byte| match byte {
                "?" | "??" => None,
                hex => Some(
                    u8::from_str_radix(hex, 16)
                        .unwrap_or_else(|_| panic!("bad byte '{hex}' in pattern '{text}'")),
                ),
            })
            .collect::<Vec<_>>();
        let mut anchor = (0, Vec::new());
        let mut run = (0, Vec::new());
        for (at, byte) in bytes.iter().enumerate() {
            match byte {
                Some(byte) => {
                    if run.1.is_empty() {
                        run.0 = at;
                    }
                    run.1.push(*byte);
                    if run.1.len() > anchor.1.len() {
                        anchor = run.clone();
                    }
                }
                None => run.1.clear(),
            }
        }
        assert!(!anchor.1.is_empty(), "pattern '{text}' has no fixed bytes");
        Self { bytes, anchor }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Every offset in `haystack` where the whole pattern matches.
    pub fn find_all(&self, haystack: &[u8]) -> Vec<usize> {
        let (anchor_at, anchor) = &self.anchor;
        memchr::memmem::find_iter(haystack, anchor)
            .filter_map(|found| found.checked_sub(*anchor_at))
            .filter(|&start| {
                haystack
                    .get(start..start + self.bytes.len())
                    .is_some_and(|window| {
                        window
                            .iter()
                            .zip(&self.bytes)
                            .all(|(byte, want)| want.is_none_or(|want| *byte == want))
                    })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_with_wildcards_anywhere_in_the_haystack() {
        let pattern = Pattern::parse("48 8B 05 ?? ?? ?? ?? 0F 28 01");
        let mut haystack = vec![0x90; 8];
        haystack.extend([0x48, 0x8B, 0x05, 1, 2, 3, 4, 0x0F, 0x28, 0x01]);
        haystack.extend([0x48, 0x8B, 0x05, 5, 6, 7, 8, 0x0F, 0x28, 0x02]);
        haystack.extend([0x48, 0x8B, 0x05, 9, 9, 9, 9, 0x0F, 0x28, 0x01]);
        assert_eq!(pattern.find_all(&haystack), [8, 28]);
        assert_eq!(pattern.len(), 10);
    }

    #[test]
    fn an_anchor_late_in_the_pattern_does_not_underflow() {
        let pattern = Pattern::parse("?? ?? 8B 01");
        // The anchor at the very start has no room for the two wildcards.
        assert_eq!(pattern.find_all(&[0x8B, 0x01, 0, 0, 0x8B, 0x01]), [2]);
        // Nor does a match run past the end.
        assert!(
            Pattern::parse("8B 01 ??")
                .find_all(&[0, 0x8B, 0x01])
                .is_empty()
        );
    }

    #[test]
    #[should_panic(expected = "no fixed bytes")]
    fn a_pattern_needs_a_fixed_byte() {
        Pattern::parse("?? ??");
    }
}
