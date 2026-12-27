# GameShelf

A tiny, fast game launcher for Windows. It shows a folder of game shortcuts instantly, with each game's Steam artwork behind it.
Has an **Automatic Steam Account Switcher** which will automatically change Steam accounts based on the account which has the game

**Made by Phenomenal. Free and open source.**

**Open source** | **Built in Rust** | **0.4-0.8% CPU** | **17 MB of RAM** | **One 1.3 MB file, nothing to install**

[**Download the latest version**](../../releases/latest)

## Screenshots

<img alt="GameShelf showing Dave the Diver" src="https://github.com/user-attachments/assets/354e133b-edb8-499b-89e2-3a266cc3e1a8" />

<img alt="GameShelf showing Nine Sols" src="https://github.com/user-attachments/assets/d01f8c6a-c033-46aa-b4e9-104c51f3ca87" />

### Frosted glass (if you don't want to use Steam banners)

<img alt="GameShelf with the desktop wallpaper as frosted glass" src="https://github.com/user-attachments/assets/8b945f31-0438-476b-9de2-43b3413d78f2" />

### Settings panel

<img width="380" align="top" alt="Settings, upper half" src="https://github.com/user-attachments/assets/e6132c6e-8bdb-42a5-a525-9d8aecf3515c" /> <img width="380" align="top" alt="Settings, lower half" src="https://github.com/user-attachments/assets/fbbb6f6d-a2ac-42eb-aeb6-6f0b51ab2c3a" />

### Resource usage

<img width="800" alt="Task Manager: GameShelf at 0.2% CPU and 16.7 MB" src="https://github.com/user-attachments/assets/8e468ce2-02bb-48a3-9dd1-ec0bfe715a03" />

## Features

- Opens a folder of game shortcuts straight away, from its own icon cache
- Steam banner, logo and play time for the game you point at, with a smooth cross-fade
- The whole window takes on the colours of that game
- Don't want banners? Turn them off and use **frosted glass** instead, which shows your desktop wallpaper softly blurred behind your games
- Switches to the Steam account a game belongs to, with Steam starting hidden in the tray
- New games get their artwork automatically
- Search by simply typing a name
- Never sees your Steam passwords ([details](#your-steam-accounts-are-safe))

## Make it yours

Press **F2** to open the settings. Every change shows immediately.

| What | What you can change |
|---|---|
| **Text** | Any font on your PC, size, bold, italic, and up to 6 lines per name (or no names at all) |
| **Icons** | Size, spacing, round corners, order by name or newest |
| **Colours** | Ready-made themes, or your own background, text and highlight colours; window opacity |
| **Game banner** | Shown on hover, on click, or off; adjustable height |
| **Glass behind the games** | The whole artwork blurred, or the banner mirrored; blur, colour, brightness, tint strength, tint colour and darkness. Each of the two keeps its own settings |
| **Wallpaper glass** | With the banner off: your desktop wallpaper as frosted glass, with its own blur and tint |
| **Window** | Show or hide the scroll bar, search bar, number of games and loading time; full screen with F11 |
| **Starting games** | One click or double click; afterwards stay open, minimise or close; automatic Steam account switching on or off |

Right-click a game to change its icon or background, choose its Steam account, or delete its shortcut.
**To use frosted glass:** press F2, set *Show game on* to **Off**, then turn on **Wallpaper glass**. *Wallpaper blur* and *Wallpaper tint* adjust how it looks.

## Light on your PC

GameShelf is written in **Rust** and draws everything itself. There is no browser or game engine inside, which is what makes many launchers heavy.

| | Measured |
|---|---|
| **CPU** | 0.4-0.8% while browsing games, about 0% when idle |
| **Memory** | 17 MB |
| **Test PC** | Intel Xeon E3-1246 v3 (2014) with DDR3 memory, Windows 10, 137 games |

Figures are from Task Manager on the author's PC and will differ a little on yours. While new artwork downloads, a small second GameShelf process runs and closes by itself when it is done.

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

## Your Steam accounts are safe

**GameShelf has no access to your Steam passwords.** It never asks for them, reads them, stores them or sends them anywhere.

- **Steam does the signing in, not GameShelf.** To switch accounts, GameShelf closes Steam, tells it which of your remembered accounts to use, and starts it again. If Steam ever needs a password or a Steam Guard code, you enter it in Steam's own window.
- **What it reads on your PC:** the names and ID numbers of the accounts Steam remembers, which games are installed, and your play time.
- **What it sends:** only the ID numbers of your games, to Steam's own servers, to find and download artwork. No account details, no tracking, no ads.
- **What it changes:** only the Steam settings that choose which account signs in. It keeps a backup next to each Steam file it changes (`*.vdf.gameshelf-backup`). Those backups stay on your PC; don't share them.
- **No administrator rights needed.**
- **Open source, so you can see for yourself:** all the code is on this page. Account switching is in `src/steam.rs`, and everything that goes online is in `src/art.rs`.

Only download GameShelf from this page. Copies from other places may have been changed.

## Build it yourself

1. Install Rust from [rustup.rs](https://rustup.rs), including the Visual Studio C++ build tools it offers.
2. In this folder, run `cargo build --release`.
3. The program is at `target\release\GameShelf.exe`.

## How it was made

GameShelf was made by Phenomenal with the help of two AI assistants, Claude and Gemini. All of the code, the security checks and the way the app works were tested and approved by Phenomenal before release.

Found a problem? Please report it on the [Issues](../../issues) page.

## Licence

GameShelf is open source under the [MIT licence](LICENSE). You can use it, change it and share it for free, as long as you keep the copyright notice.

---

GameShelf is not affiliated with Valve. Steam and all game artwork belong to their owners.
