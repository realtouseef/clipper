# Changelog

What's new in each version, newest first. It goes on the version's GitHub release, so write it
for the people who use it: short lines, no jargon.

## 0.13.0

- Clipper no longer updates itself, and the Settings gear is gone with it. To get a new version, download it from the Releases page and drag it into Applications.
- Clipper goes online only when you download a model.

## 0.12.1

- Fixed: captions cut off the tails of letters like "y" and "g". Every font now shows whole, and captions sit in the middle of their background.
- Fixed: a very long word in large captions lost its ends. It gets smaller instead.

## 0.12.0

- Exports are two to three times as fast: on an M2, a minute of video takes about nine seconds. They use a fifth of the memory too.
- Exported videos have the same colors as the editor. They used to come out slightly too light.
- Blurred and pixelated boxes no longer smear color past their edges.
- Fixed: 60 fps exports could fail when the cursor kept moving.

## 0.11.0

- Recordings open almost at once. A 15-minute one took over half a minute; now it's about a tenth of a second.
- Editing uses far less memory: about 200 MB with a recording open, however long it is. A 15-minute one could take over 2 GB while it played.
- Playing a recording takes about a tenth of the processor power it did, and jumping to a frame is three times as fast.
- Clipper does less in the background: while you record, while you edit, and while its window is closed.
- Fixed: Clipper could quit by itself when you closed a window, for example after editing a screenshot.

## 0.10.0

- Clipper moves a little: menus and dialogs come out of what you clicked, the selected tab slides to the next one, messages rise from the bottom and go back down, and buttons dim when you press them.
- New screenshots rise into the corner and fade away when their time is up. Pictures in the Library fade in once they've loaded.
- Anything you open with a shortcut still appears at once. With Reduce motion on in System Settings, things fade but don't move.
- Messages in Image tools, like the one about skipped files, show again. They were there, but invisible.

## 0.9.2

- Clipper uses far less memory once you close its window: about 150 MB with a recording open, where it could be over 1.5 GB. The window comes back just as you left it.
- Opening one recording after another no longer adds up in memory.
- Closing the window pauses the recording you were playing.

## 0.9.1

- Quitting while an export runs now stops it. Before, it kept going in the background and left half a video in your save folder.
- A WebP export that fails partway no longer saves a cut-off picture.

## 0.9.0

- Clipper updates itself. It downloads new versions in the background and installs them when you restart or quit, never while you're recording or exporting.
- New Settings, behind the gear in the sidebar: check for updates, see what's new, or switch to Beta to get new features early.
