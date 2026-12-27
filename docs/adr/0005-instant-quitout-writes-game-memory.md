# Instant quitout writes one byte of the game's memory

Instant quitout is the one place Bonfire touches a running game rather than its save files. Each supported game keeps a quit request in a manager object, the one its own quit menu sets, and Bonfire sets it. Some things it could have done instead:

- A macro that presses the menu keys. Menu layouts differ per game and per language, and a macro breaks when a key is rebound or the game drops an input.
- Killing the process. That loses the progress since the last save and can corrupt the save while it's being written.
- An injected DLL. That means shipping native code into the game, and every new game version is a crash risk.

A one-byte write does the same as the menu, without the menu.

The rules that keep the write safe:

- **It is written only in game.** At the title screen and on loading screens the flag is left alone, because a request left set there could fire later. Being in game means a player character is loaded (`WorldChrMan → PlayerIns` isn't null). Dark Souls II has no such pointer, so it's the game's step value, 30.
- **Addresses come from byte patterns, never fixed offsets.** Bonfire scans the executable's code for each global and follows the instruction to its address. The address is used only when every match agrees on one target, and that target is pointer-aligned in a writable section of the image. If a pattern finds nothing, Bonfire tries the next one. When none match, it says the version isn't supported. It never guesses.
- **The patterns and offsets are facts from public tools, not their code.** Each is noted in `savecore/src/quitout/games.rs` with its source: borgCode's MIT-licensed practice tools, SoulSplitter, veeenu's practice tools and others. Bonfire's own code reads them.
- **Easy Anti-Cheat is refused.** Writing to a game that runs Easy Anti-Cheat risks the player's account. A game with an `easyanticheat` module loaded is refused before anything is read, so the player has to start it without Easy Anti-Cheat, and so offline, on purpose. On Windows, the anti-cheat also keeps the game's memory closed.
- **The platform has to allow it.** Bonfire asks for nothing more than the operating system grants a program run by the same user. On Windows that's `OpenProcess` with read and write access, which fails for an elevated game. On Linux it's `/proc/<pid>/mem`, which Yama's `ptrace_scope` usually refuses. Bonfire doesn't work around either. It explains how to allow access (run as administrator, `sysctl` or `setcap`) and leaves the choice to the player.

Quickload can quit out first. It locks the backup root only after the quitout, and loads only once the game has reached the title screen and finished writing its save. If the quitout fails, nothing is loaded, so a quickload never lands mid-game when a character was loaded. With no character loaded it loads at once: a loading screen can't be told from the title screen, so the result says that the game may have been loading, instead of refusing every quickload from the title screen.
