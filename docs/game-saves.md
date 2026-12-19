# Game Save Locations

Where each supported game keeps its saves, as encoded in [`savecore/assets/games.json`](../savecore/assets/games.json). Checked in November 2026 against the sources listed per game. Nothing here has been checked on a real install of every game yet: Phase 7 covers that.

## Per-account folders

Every game here except Lies of P keeps its saves in a folder named after the Steam account. The games spell that name in three different ways, so the manifests use three tokens:

| Token | Spelling | Example for SteamID64 `76561198000000000` | Games |
| --- | --- | --- | --- |
| `{steamId64}` | SteamID64, 17 decimal digits | `76561198000000000` | Sekiro, Elden Ring, AC6, Nightreign |
| `{steamId64Hex}` | SteamID64, 16 lowercase hex digits | `01100001025e4c00` | DS2 SotFS, DS3 |
| `{steamAccountId}` | 32-bit account ID (SteamID64 − 76561197960265728), decimal | `39734272` | DS1R, Lies of P |

Without `--steam-id64`, existing folders are found by name. With it, the ID is converted to the game's spelling. Snapshots and restore plans always report the decimal SteamID64.

Under Proton every Windows path maps into the game's prefix: `%AppData%` is `{steamLibrary}/compatdata/<appid>/pfx/drive_c/users/steamuser/AppData/Roaming` and `%Documents%` is `.../steamuser/Documents`. `{steamLibrary}` is the `steamapps` directory of the library the game is installed in.

`.co2` files are saves made with the Seamless Co-op mods; `.bak` files are the game's own backup copy, which it writes next to the save. Both are backed up and restored with the save.

## Games

### Dark Souls Remastered (`ds1r`)

- Steam app ID: 570940
- Windows: `%Documents%\NBGI\DARK SOULS REMASTERED\{steamAccountId}\`
- Proton: `{steamLibrary}/compatdata/570940/pfx/drive_c/users/steamuser/Documents/NBGI/DARK SOULS REMASTERED/{steamAccountId}/`
- Files: `DRAKS0005.sl2`; patterns `DRAKS*.sl2`, `DRAKS*.co2` and their `.bak`
- Process: `DarkSoulsRemastered.exe` (`comm` is truncated to `DarkSoulsRemast`, which the process matcher handles)
- Sources: PCGamingWiki *Dark Souls Remastered* (Windows path, Steam app ID); SteamDB's cloud-save page for 570940 (the folder is the Steam3 account ID); Hapfel1/er-save-manager `game_profiles.py` (`steam32_dec` folder, process name); a user's dotfiles on GitHub with the Proton path and an 8-digit account folder.
- Confidence: high for the folder format and paths. Medium for the `.bak` and `.co2` patterns: DS1R isn't known to write `.bak` files, and there are listed only because they don't hurt.
- Locations: `"locations": "ds1r"` in the manifest turns on detected locations: a new snapshot gets the area the character being played is in. Only `DRAKS0005.sl2` is read. Its entries are encrypted with the game's save key, which `savecore` embeds ([ADR 0004](adr/0004-dark-souls-save-keys-are-embedded.md)). The layout (the `USER_DATA010` profile block with in-use flags and load-menu summaries, Elden Ring's fields 2 bytes later, and no SteamID) is described in [`savecore/src/detect/ds1r.rs`](../savecore/src/detect/ds1r.rs), and the names come from the game's own text through `scripts/place-names.py`. Read from real saves ([research](research/other-games-save-location.md)); covered by tests on synthetic saves.
- Characters: `"characters": "ds1r"` in the manifest turns on moving characters ([`savecore/src/characters/layout.rs`](../savecore/src/characters/layout.rs)), in `DRAKS0005.sl2` only. A slot's entry is copied as it is, still encrypted; the menu block is decrypted, given the slot's summary and in-use flag, and encrypted again with its own IV. The save records no account, so nothing in a character changes between accounts. Read from real saves ([research](research/other-games-character-transfer.md)); covered by tests on synthetic saves and tried on a copy of a real save, not yet in the game.

### Dark Souls II (`ds2`)

- Steam app ID: 236430 (the original release, sold alongside Scholar of the First Sin)
- Windows: `%AppData%\DarkSoulsII\{steamId64Hex}\`, the same folder as SotFS
- Proton: `{steamLibrary}/compatdata/236430/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsII/{steamId64Hex}/`
- Files: `DARKSII0000.sl2`; patterns `DARKSII*.sl2` and its `.bak`. The patterns keep it apart from SotFS's `DS2SOFS*` files in the shared folder, so a backup or restore of one never touches the other.
- Process: `DarkSoulsII.exe`, the same name as SotFS. The manifest hint includes the install folder (`Dark Souls II/Game/DarkSoulsII.exe`), matched against the end of the process's full path, so the two aren't mistaken for each other.
- Sources: PCGamingWiki *Dark Souls II* (path and file name); SteamDB install folders (`Dark Souls II`, `Dark Souls II Scholar of the First Sin`).
- Confidence: medium-high; not yet tried on a real install.
- Locations: `"locations": "ds2"` in the manifest turns on detected locations: a new snapshot gets the area the character being played is in. Only `DARKSII0000.sl2` is read. Its entries are encrypted with this release's save key, which `savecore` embeds ([ADR 0004](adr/0004-dark-souls-save-keys-are-embedded.md)). The layout (load-menu summaries in `USER_DATA000`, each with the slot's in-use flag and the map ID that names the area) is described in [`savecore/src/detect/ds2.rs`](../savecore/src/detect/ds2.rs), and the names come from the game's own text through `scripts/place-names.py`. Read from real saves ([research](research/other-games-save-location.md)); covered by tests on synthetic saves.
- Characters: `"characters": "ds2"` in the manifest turns on moving characters ([`savecore/src/characters/layout.rs`](../savecore/src/characters/layout.rs)), in `DARKSII0000.sl2` only. A slot is two entries, both copied as they are, still encrypted; the menu block is decrypted, given the slot's summary, which holds its in-use flag, and encrypted again with its own IV. The account is recorded only in the menu block, outside the summaries, so nothing in a character changes between accounts. The level is read from a field that grows with play in real saves but hasn't been checked against the game. Read from real saves ([research](research/other-games-character-transfer.md)); covered by tests on synthetic saves and tried on a copy of a real save, not yet in the game.

### Dark Souls II: Scholar of the First Sin (`ds2-sotfs`)

- Steam app ID: 335300
- Windows: `%AppData%\DarkSoulsII\{steamId64Hex}\`
- Proton: `{steamLibrary}/compatdata/335300/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsII/{steamId64Hex}/`
- Files: `DS2SOFS0000.sl2`; patterns `DS2SOFS*.sl2`, `DS2SOFS*.co2` and their `.bak`
- Process: `DarkSoulsII.exe`, matched with its install folder (`Dark Souls II Scholar of the First Sin/Game/DarkSoulsII.exe`) to tell it apart from the original release
- Sources: PCGamingWiki *Dark Souls II: Scholar of the First Sin* (path, file name, no Steam Cloud); Hapfel1/er-save-manager (`ds2_dsr_steamid.py`: the save stores the owner as 16 lowercase hex digits, "the same string as the save folder name"; `steam64_hex` folder); Nexus Mods and Steam discussion examples such as `01100001018e7410`; Nexus Mod Manager's DS2 game mode (process name).
- Confidence: high; confirmed on Windows in beta testing.
- Locations: `"locations": "ds2_sotfs"` in the manifest turns on detected locations: a new snapshot gets the area the character being played is in. Only `DS2SOFS0000.sl2` is read. Its entries are encrypted with this release's own save key, which `savecore` embeds ([ADR 0004](adr/0004-dark-souls-save-keys-are-embedded.md)). The layout (load-menu summaries in `USER_DATA000`, each with the slot's in-use flag and the map ID that names the area) is described in [`savecore/src/detect/ds2.rs`](../savecore/src/detect/ds2.rs), and the names come from the game's own text through `scripts/place-names.py`; both releases' map names are the same. Read from real saves ([research](research/other-games-save-location.md)); covered by tests on synthetic saves.
- Characters: `"characters": "ds2_sotfs"` in the manifest turns on moving characters ([`savecore/src/characters/layout.rs`](../savecore/src/characters/layout.rs)), in `DS2SOFS0000.sl2` only. A slot is two entries, both copied as they are, still encrypted; the menu block is decrypted, given the slot's summary, which holds its in-use flag, and encrypted again with its own IV. The account is recorded only in the menu block, outside the summaries, so nothing in a character changes between accounts. The level is read from a field that grows with play in real saves but hasn't been checked against the game. Read from real saves ([research](research/other-games-character-transfer.md)); covered by tests on synthetic saves and tried on a copy of a real save, not yet in the game. Seamless Co-op's `DS2SOFS0000.co2` is backed up but not read: no real one was checked.

### Dark Souls III (`ds3`)

- Steam app ID: 374320
- Windows: `%AppData%\DarkSoulsIII\{steamId64Hex}\`
- Proton: `{steamLibrary}/compatdata/374320/pfx/drive_c/users/steamuser/AppData/Roaming/DarkSoulsIII/{steamId64Hex}/`
- Files: `DS30000.sl2`; patterns `DS3*.sl2`, `DS3*.co2` and their `.bak`
- Process: `DarkSoulsIII.exe`
- Sources: PCGamingWiki *Dark Souls III* (path; Steam Cloud is off by default); several guides and mod pages showing hex folders that start with `0110000` (e.g. `011000013e6b4fbd`, `0110000100000666`); er-save-manager's process monitor (process name).
- Confidence: high for the hex folder. Note that er-save-manager's profile lists DS3 with the decimal default, which contradicts every example folder name found, so it was not followed. The Phase 1 manifest assumed decimal folders and would never have found a real DS3 save.
- Locations: `"locations": "ds3"` in the manifest turns on detected locations: a new snapshot gets the area the character being played is in. The save's entries are encrypted with the game's save key, which `savecore` embeds ([ADR 0004](adr/0004-dark-souls-save-keys-are-embedded.md)). The layout (the `USER_DATA010` profile block with the SteamID, in-use flags and load-menu summaries, like Elden Ring's) is described in [`savecore/src/detect/ds3.rs`](../savecore/src/detect/ds3.rs), and the names come from the game's own text through `scripts/place-names.py`. Read from real saves ([research](research/other-games-save-location.md)); covered by tests on synthetic saves. Seamless Co-op's `DS30000.co2` is read when it's the file that changed, but no real one was checked.
- Characters: `"characters": "ds3"` in the manifest turns on moving characters ([`savecore/src/characters/layout.rs`](../savecore/src/characters/layout.rs)), in `DS30000.sl2` and `DS30000.co2`. Within an account, a slot's entry is copied as it is, still encrypted. A slot's data records the owner's SteamID64 once; from another account, the entry is decrypted, the ID replaced, and the entry encrypted again with its own IV. The menu block is decrypted, given the slot's summary and in-use flag, and encrypted again with its own IV. Read from real saves ([research](research/other-games-character-transfer.md)); covered by tests on synthetic saves and tried on a copy of a real save, not yet in the game. The real saves had one character, so the `0x22A` step between summaries is still unconfirmed by a second.

### Sekiro: Shadows Die Twice (`sekiro`)

- Steam app ID: 814380
- Windows: `%AppData%\Sekiro\{steamId64}\`
- Proton: `{steamLibrary}/compatdata/814380/pfx/drive_c/users/steamuser/AppData/Roaming/Sekiro/{steamId64}/`
- Files: `S0000.sl2`, `S0000.sl2.bak`; patterns `S*.sl2`, `S*.sl2.bak`
- Process: `sekiro.exe`
- Sources: PCGamingWiki *Sekiro: Shadows Die Twice* (path, file, Steam Cloud on); Steam discussions with a 17-digit folder (`76561198050354046`); er-save-manager profile (`steam64_dec`, `sekiro.exe`).
- Confidence: high.
- Locations: `"locations": "sekiro"` in the manifest turns on detected locations: a new snapshot gets the area the character being played is in. The layout (the `USER_DATA010` profile block with the SteamID, in-use flags and load-menu summaries, like Elden Ring's) is described in [`savecore/src/detect/sekiro.rs`](../savecore/src/detect/sekiro.rs), and the names come from the game's own text through `scripts/place-names.py`. Read from real saves ([research](research/other-games-save-location.md)); covered by tests on synthetic saves.
- Characters: `"characters": "sekiro"` in the manifest turns on moving characters, as for Elden Ring ([`savecore/src/characters/layout.rs`](../savecore/src/characters/layout.rs)), in `S0000.sl2` only. A slot's data records the owner's SteamID64, which a copy to another account rewrites. Read from real saves ([research](research/other-games-character-transfer.md)); covered by tests on synthetic saves, not yet tried in the game.

### Elden Ring (`elden-ring`)

- Steam app ID: 1245620
- Windows: `%AppData%\EldenRing\{steamId64}\`
- Proton: `{steamLibrary}/compatdata/1245620/pfx/drive_c/users/steamuser/AppData/Roaming/EldenRing/{steamId64}/`
- Files: `ER0000.sl2`, `ER0000.sl2.bak`; Seamless Co-op `ER0000.co2`, `ER0000.co2.bak`
- Process: `eldenring.exe`
- Sources: PCGamingWiki *Elden Ring*; tested on Linux in Phase 0 ([phase0-findings.md](phase0-findings.md)).
- Confidence: confirmed on a real install (Proton).
- Not covered: saves from other mods such as Convergence (`.cnv`, `.cnvco2`); add them with an override file if needed.
- Locations: `"locations": "elden_ring"` in the manifest turns on detected locations (see [`savecore/src/characters/elden_ring.rs`](../savecore/src/characters/elden_ring.rs)).
- Characters: `"characters": "elden_ring"` in the manifest turns on moving characters. The file layout (10 slots with MD5s, the `USER_DATA010` profile block with the SteamID, in-use flags and load-menu summaries) is described in [`savecore/src/characters/elden_ring.rs`](../savecore/src/characters/elden_ring.rs), and moving a character in [`savecore/src/characters/layout.rs`](../savecore/src/characters/layout.rs). Offsets match established save tools; covered by tests on synthetic saves, and tried by hand on Windows.

### Armored Core VI: Fires of Rubicon (`ac6`)

- Steam app ID: 1888160
- Windows: `%AppData%\ArmoredCore6\{steamId64}\`
- Proton: `{steamLibrary}/compatdata/1888160/pfx/drive_c/users/steamuser/AppData/Roaming/ArmoredCore6/{steamId64}/`
- Files: `AC60000.sl2`, `AC60000.sl2.bak`; patterns `AC6*.sl2`, `AC6*.co2` and their `.bak`
- Process: `armoredcore6.exe`
- Sources: PCGamingWiki *Armored Core VI* (path, file, Steam Cloud on); save-location guides naming `AC60000.sl2.bak`; er-save-manager profile (`steam64_dec`, `.co2`, `armoredcore6.exe`); several mod tools using `armoredcore6.exe`.
- Confidence: medium-high. No source showed an actual folder name; decimal is inferred from er-save-manager and from AC6 sharing Elden Ring's engine and save code.

### Elden Ring Nightreign (`nightreign`)

- Steam app ID: 2622380
- Windows: `%AppData%\Nightreign\{steamId64}\`
- Proton: `{steamLibrary}/compatdata/2622380/pfx/drive_c/users/steamuser/AppData/Roaming/Nightreign/{steamId64}/`
- Files: `NR0000.sl2`, `NR0000.sl2.bak`; Seamless Co-op (Seamless Duo) `NR0000.co2`, `NR0000.co2.bak`
- Process: `nightreign.exe`
- Sources: PCGamingWiki *Elden Ring Nightreign* (path, file, Steam Cloud on); save guides describing a SteamID64 folder and the `.bak`; NRBackups and Night-Reign-Mod-Switch on GitHub (`.co2` and `.bak` names); er-save-manager profile (`steam64_dec`); OptiScaler and Smithbox (process name).
- Confidence: medium-high, for the same reason as AC6: no actual folder name was seen.

### Lies of P (`lies-of-p`)

- Steam app ID: 1627720
- Windows and Proton: `{installDir}/LiesofP/Saved/SaveGames/{steamAccountId}/`, i.e. inside the install folder (`steamapps/common/Lies of P/...`), not in `%LocalAppData%`. The Linux path is the same, because the install folder is native; nothing lives in the Proton prefix.
- Files: `*.sav` (`SaveData-<n>_Character_<slot>.sav`, `Account_<n>.sav`, `OptionSlot.sav`); the folder also has `steam_autocloud.vdf`.
- Process: `LOP-Win64-Shipping.exe` (the Unreal shipping binary under `LiesofP/Binaries/Win64`; `comm` is `LOP-Win64-Shipp`). Beta testing on Windows showed the game isn't detected under the old guess `LiesofP-Win64-Shipping.exe`, which the manifest still lists as a fallback.
- Sources: PCGamingWiki *Lies of P* (Steam saves under `{game}\LiesofP\Saved\SaveGames\<user-id>`; `%LocalAppData%` is the Microsoft Store config); SteamDB via a Steam discussion (macOS path uses `{Steam3AccountID}`); GitHub examples of real folders: `.../common/Lies of P/LiesofP/Saved/SaveGames/76943598`, `.../SaveGames/255732468`, `.../SaveGames/855023306`; a Steam guide on moving Game Pass saves (file names); ReversedC/Cloudredirect (process name).
- Confidence: high for the location and folder format. Medium-high for the process name: several Steam posts give the path `Lies of P\LiesofP\Binaries\Win64\LOP-Win64-Shipping.exe`; still to confirm on a real install. The Phase 1 manifest pointed at `%LocalAppData%\LiesofP\Saved\SaveGames`, which only holds config on Steam.

## Steam Cloud

Elden Ring, Nightreign, AC6, Sekiro, DS1R and Lies of P sync saves through Steam Auto-Cloud; DS2 SotFS and DS3 don't. Auto-Cloud leaves `steam_autocloud.vdf` in each directory it manages, and restore plans warn when the target has one: Steam may upload the restored file, or, if another machine changed the cloud copy, show a conflict prompt on the next launch. Keep the local files in that prompt.

## Open questions

- Folder names for AC6 and Nightreign weren't seen in any source (decimal inferred).
- The Lies of P process name hasn't been checked on an install.
- Restore timing at the title screen is only known for Elden Ring.
- PCGamingWiki and SteamDB block automated page fetches; PCGamingWiki was read through its MediaWiki API, and SteamDB only through search snippets and quotes.
