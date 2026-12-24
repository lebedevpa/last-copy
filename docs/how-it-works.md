# How Last Copy works, and where its promises end

## The comparison

1. Both places are listed. Links are never followed. If one place lies inside the other, the inner one is left out of the outer one, so a file cannot match itself. The very same file reachable from both places (a hard link) is not a copy of itself either.
2. A file in the new place whose size no old file has is not opened at all.
3. For the rest, the first and the last 64 KiB are read. A file of up to 128 KiB is therefore read whole at this step, whatever its size.
4. Where a question remains (an old file and a candidate, or two old files that look like copies of each other), both are read to the end. "Found" is said only when every byte of both was read and their BLAKE3 hashes are equal. A sample alone never makes a match.
5. A larger old file whose size nobody else has is not read to the end: it is "only in the old place" anyway. This is where most of the time is saved.

Before the answer is shown there is a second look. The old place is listed again from the start: an old file that changed, vanished or appeared during the check is listed as "not checked", not as found and not as missing. In the new place only the files that were about to count as twins are looked at again, together with the folders that lead to them. A file added after its folder was listed may be missed until the next check; that cannot produce a false "found".

A file is told from its later self by a stamp: where it lives on the disk, its size and its two times. Disks keep those times in steps: a few milliseconds on older Linux kernels, a second on HFS+, two seconds on FAT. A change that lands in the same step as the one before it leaves both times as they were. So when a file was touched less than three seconds before it was listed, the check waits, before it reads anything, until that time is three seconds old (six seconds at most). What is read is the file as it is after the wait, and every change from then on lands in a later step and moves the stamp. When no file is that recent, nothing is waited for.

## What counts as doubt

What could not be read or did not stay the same is not counted as found: a file or folder without permission, a read error, a file that changed while it was read, a cloud placeholder whose content is not on the disk (on Linux only placeholders named like `.name.icloud` are recognised), a link that leads out of the place. Trash cans, caches and service files that every system recreates are counted and shown under "Skipped". Empty files are skipped too: there is nothing in them to lose.

A trash can cannot be picked as the new place: what lies in it is on its way out.

## Collecting

Every collection goes into a brand-new folder that the program makes inside the folder you choose: "Only on the old disk", with a number if that name is taken. The folder you choose may not be the old place or lie inside it; the old place is recognised by what it is on the disk, not by its name, so renaming it after the check does not help. Free space is checked before the first byte.

- A file is copied only if it still is the file the check saw: same place on the disk, same size, same times. Its stamp is taken before the first byte and after the last.
- The copy is written under a temporary name (ending in `.last-copy-partial`), flushed to the disk, and read back. Before reading back the program asks the system to drop its cached copy of the file; this is a request, its result is not checked, so the reading is not guaranteed to come from the disk itself. The hash of what was read back must equal the hash of what was written. Only then does the file get its real name, and only onto a free name: nothing is ever written over.
- While the work goes on, the collection's folder is called "Only on the old disk (not finished, Last Copy)" and holds a small file, `.last-copy-not-finished`. A later check does not count anything in such a folder as found, wherever the folder was moved and whatever it was renamed to, and no new collection is put into it. If such a file cannot be read, doubt counts as "it is there".
- At the end the folder gets its real name, the sign comes off, and then everything is looked at one last time: the path must still lead to the very folder that was made, and every counted copy must still be the file that was proven. A copy that was changed, a folder that was moved, a disk that refused to confirm the write: then nothing unproven is counted, and the window says what happened in words.
- One exception to "clearly marked": if the disk fails at the very end, after the sign came off, the program puts the sign back. If even that cannot be written, the folder keeps its real name and looks finished; the program counts 0 copies, and the window says in words, with the folder's path, that the folder is not confirmed. A later check reads the files themselves and may find whole files there.
- A stopped or interrupted collection stays as it is, clearly marked. It cannot be continued. The program does not remove it and never advises you to delete anything.

## Everything the program renames or deletes

In the whole program there are two renames and two deletions, all inside the collection's own new folder:

- its own proven temporary file gets its real name;
- the collection's folder gets its real name, once, and is never renamed again;
- its own unfinished temporary file is removed when a copy fails;
- its own sign file is removed as the last step.

Both deletions go through the open folder and happen only if the name still leads to the very file this run created.

## Whom it defends, and against what

An ordinary person and ordinary programs that change files at the same time: a cloud sync, a messenger, the person in a file manager, a second Last Copy. Against these the program must not lose, overwrite or count anything it should not.

Someone with access to your folders who deliberately swaps files at the right microsecond is outside the model.

## Known limits

- The answer is true at the moment of the last look. Check again before you part with the old disk.
- Reading goes in one thread, one file after another.
- Only file content is compared and copied: no extended attributes, permissions, ownership or resource forks.
- If the new disk does not accept a file's name (a colon on exFAT, for example), the file is listed as not copied; it is not renamed for you.
- A re-compressed photo is other bytes and is listed as missing.
- Known and left as it is: a file with a very long name (about 200 characters or more) that itself ends in `.last-copy-partial` is collected whole, but may get " (2)" added to its name although no other file has that name.
- Known and left as it is: if, while a collection is running, another program replaces the sign file in its folder with an exact copy of it (some sync programs save files that way), a check running at that moment calls the collection interrupted instead of running. The collection then ends with its real name but with the replaced sign still inside: its copies are whole, the program does not remove the other program's file, and later checks skip that folder and name it. The window's text for this case says the name still reads "not finished", which is not accurate.
- A file of yours whose name ends in `.last-copy-partial` is never counted as found in the new place, and inside an interrupted collection it is taken for one of the program's own unfinished pieces: it is listed on a line of its own and not carried over.
- On file systems that have no "keep this folder" request at all (some network and FUSE file systems answer `EINVAL` or `ENOTSUP`), the collection goes on; there, no program can promise that names survive a sudden power cut. Which file systems answer this way was not tested.
- Whether a file was touched a moment ago is judged by this computer's clock. On a network disk whose server clock runs behind, a file changed twice within one step of that disk's times can still pass for unchanged. A time more than three seconds in the future is taken as it is. The coarse steps of HFS+ and FAT were imitated in tests; real disks with those file systems were not tried.
- Locks do not work on some network disks; there, a collection that is running reads as an interrupted one.
- Disk failures and late-arriving sync files were simulated in tests, not produced with real failing hardware.
- Picture previews: JPEG, PNG, GIF, WebP, BMP, TIFF. HEIC and RAW files are compared and copied like any file but have no preview.
- macOS: not tested. Windows: not supported.
