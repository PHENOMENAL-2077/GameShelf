# GameShelf

A tiny, fast game launcher for Windows. It shows a folder of game shortcuts instantly, with each game's Steam artwork behind it.

**Made by Phenomenal**

## Features

- Opens a folder of game shortcuts straight away, from its own icon cache
- Steam banner, logo and play time for the game you point at, with a smooth cross-fade
- Switches to the Steam account a game belongs to, with Steam starting hidden in the tray
- Fonts, icon size, colours, blur, tint and more, all in one settings panel (F2)
- Light on the CPU and memory: one small program, nothing to install

## Set it up on a new PC

You need 64-bit Windows 10 or 11, and an internet connection for the artwork.

1. **Install Steam** and your games.
2. **Sign in once to every Steam account you use**, with *Remember me* ticked. GameShelf can only switch to accounts that Steam remembers. It never sees or stores a password.
3. **Make a folder called `Games` on your desktop.** GameShelf opens it by itself. A folder somewhere else works too: choose it with F2 → *Choose folder*.
4. **Put your game shortcuts in it.** In the Steam Library, right-click a game → *Manage* → *Add desktop shortcut*, then move the shortcut into the folder.
5. **Download `GameShelf.exe`** from the *Releases* page and put it somewhere it can stay, such as `Documents\GameShelf`.
6. **Start it.** Windows may say "Windows protected your PC", because the program isn't signed. If you trust this download, click *More info* → *Run anyway*.
7. **Leave it open for a while the first time.** The artwork downloads slowly on purpose, to keep the CPU free. With many games this takes several minutes.
8. **Pin it:** right-click its taskbar icon → *Pin to taskbar*.

## Move your settings from another PC

1. Close GameShelf on both PCs.
2. Press Win+R, enter `%LOCALAPPDATA%` and copy the `GameShelf` folder to the same place on the new PC.
3. Copy your `Games` folder too. Shortcuts with your own icons need those icon files at the same location as before.
4. If your games folder has a different path on the new PC, choose it again with F2 → *Choose folder*.

## Add a game

- Put its shortcut in the folder, or
- press Ctrl+N and enter the Steam ID (the number in the game's store page address) and a name.

The artwork is added automatically. For games that aren't on Steam, right-click → *Change background* and pick a wide picture, about 1920 x 620.

## Keys

| Key | What it does |
|---|---|
| F2 | Settings |
| F5 | Reload all icons |
| F11 | Full screen |
| Ctrl+N | New shortcut |
| Enter | Play the selected game |
| Del | Delete the selected shortcut (asks first, goes to the Recycle Bin) |
| Typing | Search |

## If something isn't right

- **Wrong Steam account:** right-click the game → *Steam account* and choose the right one.
- **Steam asks for a password:** sign in to that account once with *Remember me* ticked.
- **Start fresh:** close GameShelf and delete `%LOCALAPPDATA%\GameShelf`. Your games and shortcuts are not touched.

## What it touches

- It contacts Steam's servers only to find and download artwork, and sends them only the ID numbers of your games.
- To switch accounts it closes Steam, changes which remembered account signs in, and starts Steam again. It keeps a backup next to each Steam file it changes (`*.vdf.gameshelf-backup`).

## Build it yourself

1. Install Rust from [rustup.rs](https://rustup.rs), including the Visual Studio C++ build tools it offers.
2. In this folder, run `cargo build --release`.
3. The program is at `target\release\GameShelf.exe`.

---

GameShelf is not affiliated with Valve. Steam and all game artwork belong to their owners.
