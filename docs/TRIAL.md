# Trying Kosh out

Thank you for helping. For two weeks, use Kosh for your ordinary work and tell us what goes wrong. The most important question is: **did any file get lost or changed that should not have been?**

The trial begins when the first version is on the [page of releases](https://github.com/karan-aithal/kosh/releases). It is not there yet.

## Before you start

1. **Make a backup of your files, with another program than Kosh, on another drive.** Kosh is new. Please don't take part without one.
2. You need a PC with Ubuntu 22.04. If you have a newer Ubuntu, you are welcome too, but that has not been tried yet.

## Install it

Download the file that ends in `_amd64.deb`. Then open a terminal in the folder it is in:

```sh
sudo apt install ./kosh_*_amd64.deb
```

Kosh is now in the applications menu. Your old file manager stays as it is.

A newer version is installed in the same way. Close Kosh first. Settings and history stay.

## What to do

Use it as you would use any file manager. If you like, try a few of these as well:

- Copy a large folder, and stop it halfway
- Move, rename and delete some files, then take it back with **Ctrl+Z**
- Do the same on a USB stick, and with a drive from Windows
- Search for a word inside your documents with **Ctrl+Shift+F**
- Open a folder on a server, if you use one. **There is no trash and no undo there**
- Rename many files at once, or look for duplicates

For tools that change many files, begin with a folder of copies. [The guide](GUIDE.md) explains everything; **Ctrl+Shift+P** finds every command by name.

## If a file is lost or wrong

1. Stop using Kosh, and don't empty the trash.
2. Look into the trash, and into the history with **Ctrl+Shift+H**. Most things can be undone there.
3. Write down what you did last, and when.
4. Keep the folder `~/.local/share/io.github.karan_aithal.kosh`. It holds the history, which can show what happened. It also holds names of your files, so **don't put it on a public page.**
5. Report it, even if you are not sure that it was Kosh.

## Report something

[Open an issue](https://github.com/karan-aithal/kosh/issues/new/choose). You need an account at GitHub, which is free. The page is public: leave out names of files and servers that nobody should see. If you don't want an account, tell the person who invited you.

A security problem should stay private: see [SECURITY.md](../SECURITY.md).

Kosh sends nothing by itself, so we only know what you tell us. This command shows your version:

```sh
dpkg-query -W kosh
```

## After two weeks

Please answer these, even if everything went well:

1. On how many days did you use it, roughly?
2. Did any file get lost or changed that should not have been?
3. What stopped you, or made you go back to your old file manager?
4. What did you like?
5. Which system do you have, and which drives or servers did you use?

## Stop

```sh
sudo apt remove kosh
```

Your files stay. So do your settings and history; [the README](../README.md#remove-it) says where they are.
