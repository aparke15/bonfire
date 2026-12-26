//! Where each game keeps its quit-to-title request and how to tell that a
//! character is loaded.
//!
//! Every game has a "manager" singleton reached through a global pointer.
//! Setting one byte in it makes the game quit to the title screen, the same
//! as choosing Quit Game from the menu. The globals are found with byte
//! patterns ([`Locator`]); the offsets inside the managers have stayed put
//! across each game's patches, except where noted.
//!
//! None of this is documented by FromSoftware. It comes from the community's
//! open-source practice tools, cross-checked between two of them wherever
//! possible:
//!
//! - borgCode's SilkySouls (DS1R), SilkySouls2, SilkySouls3, SekiroTool,
//!   TarnishedTool (Elden Ring) and AutoHitCounter, all MIT;
//! - veeenu's practice tools (DS3, Sekiro, Elden Ring) and fruizt's Dark
//!   Souls Remastered practice tool;
//! - FrankvdStam's SoulSplitter.
//!
//! Only the facts (byte patterns and offsets) are taken from them; no code.

/// A global variable holding a pointer to one of the game's managers.
#[derive(Debug)]
pub(crate) struct Global {
    pub name: &'static str,
    /// Tried in order; the first that finds exactly one address wins.
    pub locators: &'static [Locator],
}

/// Code that refers to a [`Global`].
#[derive(Debug)]
pub(crate) struct Locator {
    pub pattern: &'static str,
    pub address: Address,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Address {
    /// A 7-byte x86-64 instruction (`REX.W 8B/89 ModRM disp32`) starts this
    /// many bytes into the match; the global is at its end plus the
    /// displacement.
    RipRelative(usize),
    /// The global's 32-bit address is this many bytes into the match
    /// (32-bit code).
    Absolute(usize),
}

/// A place in a manager: `offset` bytes past where the global points.
#[derive(Debug)]
pub(crate) struct Field {
    pub global: &'static Global,
    pub offset: u64,
}

/// How to tell a character is loaded. At the title screen and while
/// loading it isn't, and a quitout would do nothing useful.
#[derive(Debug)]
pub(crate) enum InGame {
    /// While the pointer at the field (the player character) is set.
    Pointer(Field),
    /// The same, with the offset depending on the file version.
    PointerByVersion {
        global: &'static Global,
        offset: fn([u16; 4]) -> u64,
    },
    /// While the 32-bit value at the field equals this.
    Equals(Field, u32),
}

#[derive(Debug)]
pub(crate) struct Spec {
    /// The manifest slug.
    pub slug: &'static str,
    /// 4 for a 32-bit game, 8 for 64-bit.
    pub pointer_size: u8,
    /// The quit-to-title request...
    pub flag: Field,
    /// ...and the byte that makes it.
    pub flag_value: u8,
    pub in_game: InGame,
}

/// The games instant quitout supports.
pub(crate) fn spec(slug: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|spec| spec.slug == slug)
}

pub(crate) static SPECS: &[Spec] = &[
    Spec {
        slug: "ds1r",
        pointer_size: 8,
        // SilkySouls writes 2; fruizt: "writing 2 here is what quits out".
        flag: Field {
            global: &DS1R_MENU_MAN,
            offset: 0x24C,
        },
        flag_value: 2,
        in_game: InGame::Pointer(Field {
            global: &DS1R_WORLD_CHR_MAN,
            offset: 0x68,
        }),
    },
    Spec {
        slug: "ds2",
        pointer_size: 4,
        // SilkySouls2, vanilla 1.0.11 and 1.0.12: step 30 is in game.
        flag: Field {
            global: &DS2_GAME_MANAGER_IMP_32,
            offset: 0xDF1,
        },
        flag_value: 6,
        in_game: InGame::Equals(
            Field {
                global: &DS2_GAME_MANAGER_IMP_32,
                offset: 0xDEC,
            },
            30,
        ),
    },
    Spec {
        slug: "ds2-sotfs",
        pointer_size: 8,
        // SilkySouls2, Scholar 1.0.2 and 1.0.3.
        flag: Field {
            global: &DS2_GAME_MANAGER_IMP_64,
            offset: 0x24B1,
        },
        flag_value: 6,
        in_game: InGame::Equals(
            Field {
                global: &DS2_GAME_MANAGER_IMP_64,
                offset: 0x24AC,
            },
            30,
        ),
    },
    Spec {
        slug: "ds3",
        pointer_size: 8,
        // veeenu and SilkySouls3 agree on both offsets.
        flag: Field {
            global: &DS3_MENU_MAN,
            offset: 0x250,
        },
        flag_value: 1,
        in_game: InGame::Pointer(Field {
            global: &DS3_WORLD_CHR_MAN,
            offset: 0x80,
        }),
    },
    Spec {
        slug: "sekiro",
        pointer_size: 8,
        // veeenu and SekiroTool agree on the flag; SekiroTool and
        // SoulSplitter on the player.
        flag: Field {
            global: &SEKIRO_MENU_MAN,
            offset: 0x23C,
        },
        flag_value: 1,
        in_game: InGame::Pointer(Field {
            global: &SEKIRO_WORLD_CHR_MAN,
            offset: 0x88,
        }),
    },
    Spec {
        slug: "elden-ring",
        pointer_size: 8,
        // TarnishedTool's GameMan "should quitout" byte.
        flag: Field {
            global: &ER_GAME_MAN,
            offset: 0x10,
        },
        flag_value: 1,
        in_game: InGame::PointerByVersion {
            global: &ER_WORLD_CHR_MAN,
            offset: elden_ring_player_offset,
        },
    },
];

/// Where `WorldChrMan` points at the player: it moved in patch 1.07 (file
/// version 1.7), per TarnishedTool and SoulSplitter.
pub(crate) fn elden_ring_player_offset(version: [u16; 4]) -> u64 {
    if version[0] <= 1 && version[1] <= 6 {
        0x18468
    } else {
        0x1E508
    }
}

const fn rip(pattern: &'static str, instruction: usize) -> Locator {
    Locator {
        pattern,
        address: Address::RipRelative(instruction),
    }
}

const fn absolute(pattern: &'static str, at: usize) -> Locator {
    Locator {
        pattern,
        address: Address::Absolute(at),
    }
}

static DS1R_MENU_MAN: Global = Global {
    name: "MenuMan",
    locators: &[
        // fruizt
        rip("48 8B 05 ?? ?? ?? ?? 48 63 C9 89 54 88 30", 0),
        // SilkySouls
        rip("81 F9 F3 01", 8),
    ],
};

static DS1R_WORLD_CHR_MAN: Global = Global {
    name: "WorldChrMan",
    locators: &[
        // fruizt: `cmp [rax+68h], rcx`, the player check itself.
        rip("48 8B 05 ?? ?? ?? ?? 48 39 48 68 0F 94 C0 C3", 0),
        // SoulSplitter
        rip("48 8B 0D ?? ?? ?? ?? 0F 28 F1 48 85 C9 74 ?? 48 89 7C", 0),
    ],
};

static DS2_GAME_MANAGER_IMP_32: Global = Global {
    name: "GameManagerImp",
    locators: &[
        // SoulSplitter
        absolute(
            "8B F1 8B 0D ?? ?? ?? 01 8B 01 8B 50 28 FF D2 84 C0 74 0C",
            4,
        ),
        // SilkySouls2
        absolute("A1 ?? ?? ?? ?? 56 8B B0 CC 0C 00 00", 1),
    ],
};

static DS2_GAME_MANAGER_IMP_64: Global = Global {
    name: "GameManagerImp",
    locators: &[
        // SoulSplitter
        rip("48 8B 35 ?? ?? ?? ?? 48 8B E9 48 85 F6", 0),
        // SilkySouls2, AutoHitCounter
        rip("89 59 0C 88", 5),
    ],
};

static DS3_MENU_MAN: Global = Global {
    name: "MenuMan",
    locators: &[
        // veeenu
        rip(
            "48 89 15 ?? ?? ?? ?? 44 8B 82 ?? ?? ?? ?? 44 8B 8A ?? ?? ?? ?? 48 8B C3",
            0,
        ),
    ],
};

static DS3_WORLD_CHR_MAN: Global = Global {
    name: "WorldChrMan",
    locators: &[
        // veeenu
        rip(
            "48 8B 1D ?? ?? ?? 04 48 8B F9 48 85 DB ?? ?? 8B 11 85 D2 ?? ?? 8D",
            0,
        ),
        // SoulSplitter
        rip(
            "48 8B 0D ?? ?? ?? ?? 45 33 C0 48 8D 55 E7 E8 ?? ?? ?? ?? 0F 2F 73 70 72 0D F3 ?? ?? ?? ?? ?? ?? ?? ?? 0F 11 43 70",
            0,
        ),
    ],
};

static SEKIRO_MENU_MAN: Global = Global {
    name: "MenuMan",
    locators: &[
        // veeenu
        rip("48 8B 05 ?? ?? ?? ?? 48 63 C9 89 54 88 20 C3", 0),
        // SekiroTool
        rip("48 8B 05 ?? ?? ?? ?? 48 8B 88 88 30", 0),
        // SoulSplitter
        rip("48 8B 05 ?? ?? ?? ?? 0F B6 D1 48 8B 88 08 33 00 00", 0),
    ],
};

static SEKIRO_WORLD_CHR_MAN: Global = Global {
    name: "WorldChrMan",
    locators: &[
        // SoulSplitter
        rip("48 8B 35 ?? ?? ?? ?? 44 0F 28 18", 0),
        // SekiroTool
        rip("48 8B 3D ?? ?? ?? ?? 40 32", 0),
    ],
};

static ER_GAME_MAN: Global = Global {
    name: "GameMan",
    locators: &[
        // TarnishedTool
        rip("48 8B 05 ?? ?? ?? ?? 0F 28 01 0F 11 80 B0 0A 00 00 C3", 0),
    ],
};

static ER_WORLD_CHR_MAN: Global = Global {
    name: "WorldChrMan",
    locators: &[
        // TarnishedTool
        rip(
            "41 8B F0 48 8B DA 48 8B F9 4C 8B B5 E8 00 00 00 4C 8B BD F0 00 00 00 45 33 E4",
            26,
        ),
        // SoulSplitter
        rip(
            "48 8B 35 ?? ?? ?? ?? 48 85 F6 ?? ?? BB 01 00 00 00 89 5C 24 20 48 8B B6",
            0,
        ),
    ],
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quitout::pattern::Pattern;

    fn globals(spec: &Spec) -> Vec<&'static Global> {
        let mut globals = vec![spec.flag.global];
        globals.push(match &spec.in_game {
            InGame::Pointer(field) | InGame::Equals(field, _) => field.global,
            InGame::PointerByVersion { global, .. } => *global,
        });
        globals
    }

    #[test]
    fn every_pattern_parses_and_holds_its_address() {
        for spec in SPECS {
            for global in globals(spec) {
                assert!(!global.locators.is_empty(), "{} {}", spec.slug, global.name);
                for locator in global.locators {
                    let pattern = Pattern::parse(locator.pattern);
                    let (end, size) = match locator.address {
                        Address::RipRelative(at) => (at + 7, 8),
                        Address::Absolute(at) => (at + 4, 4),
                    };
                    assert_eq!(usize::from(spec.pointer_size), size, "{}", spec.slug);
                    // The address bytes may lie past the pattern (SilkySouls'
                    // DS1R one), but never far.
                    assert!(end <= pattern.len() + 16, "{}", locator.pattern);
                }
            }
        }
    }

    #[test]
    fn supported_games_are_in_the_manifest() {
        let manifests = crate::manifest::built_in().unwrap();
        for spec in SPECS {
            assert!(
                manifests.iter().any(|manifest| manifest.slug == spec.slug),
                "{}",
                spec.slug
            );
        }
        assert!(spec("ac6").is_none());
        assert!(spec("ds3").is_some());
    }

    #[test]
    fn elden_ring_player_moved_in_1_07() {
        assert_eq!(elden_ring_player_offset([1, 2, 3, 0]), 0x18468);
        assert_eq!(elden_ring_player_offset([1, 6, 0, 0]), 0x18468);
        assert_eq!(elden_ring_player_offset([1, 7, 0, 0]), 0x1E508);
        assert_eq!(elden_ring_player_offset([1, 16, 1, 0]), 0x1E508);
        assert_eq!(elden_ring_player_offset([2, 0, 0, 0]), 0x1E508);
    }
}
