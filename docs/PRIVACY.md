# Privacy

Captus has no network code: no uploads, no telemetry, no accounts, no update check. Its windows load only files that are part of the app, and their content policy blocks anything remote. Error messages go to the standard error output and never hold pictures, clipboard content or recognised text.

## What Captus keeps

| What | Where | For how long |
|---|---|---|
| Shots in the queue, with their notes | Memory | Until you paste, remove or clear them, or quit |
| The last batch that left the queue, for "Bring back last shots" | Memory | Until you bring it back, the next batch leaves, or you quit |
| Files made for pasting | `captus-paste` in your temp folder | Until a later paste replaces them, you clear the queue, or quit. After a crash, until the next start |
| Pictures from the `captus` command | `captus-agent` in your temp folder | A day while Captus runs. Older ones go at the next start |
| Saved shots | The folder you choose, or `Pictures/Captus` | Until you delete them, or for the days you set |
| Recordings | The folder you choose, or `Captus` in your videos folder | Until you delete them |
| Settings, with your list of hidden windows | The app's settings folder, with a backup copy, and a copy of a damaged settings file if there was one | Until you delete them |

- Captures are saved as files only if you set a save folder, export from the editor, or use `captus ... --keep`.
- Old saved shots go to the Trash, not away for good. That is off by default, and files you kept on purpose or renamed stay.
- Captus copies each shot, or the whole queue, to the clipboard. Other apps can read the clipboard, and a clipboard manager may store it.
- Text recognition runs on this computer. The text goes to the clipboard and is not stored.

## The `captus` command (macOS)

It lets a tool such as Claude Code ask for pictures of the screen. **It is off until you turn it on.** While it is off there is no socket to talk to. While it is on, any program that runs as you can use it, not only Claude. The socket is a file in your own settings folder that only your user account may open. What the tool then does with a picture is up to that tool.

With it on, a program can get:

- A picture of a screen, an area or one window, or the text in it. "Claude looked" shows in the menu bar.
- The app names, titles and positions of the windows on screen.
- An area you pick yourself, when it asks you to.
- The shots waiting in your queue, and how many there are. It can also empty the queue.
- The paths of your newest saved shots.

"Never show Claude" is a list of words. A window is left out when a word is in its app name, its app identifier or its title. Upper case and accents do not matter. Notifications and the Captus editor are always left out. If Captus cannot tell which windows are hidden, it gives no picture.

What the list does not cover:

- Shots you took yourself. If one shows a hidden window, the queue, the saved shots and an area you pick for the tool show it too.
- A secret in a window that none of your words match.
- A menu or a small panel that belongs to a hidden window, when only the title of that window matched and not its app.
