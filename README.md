# WikiHub

One window for all my Windows programs: install them, update them with one click, start them.

![WikiHub with the list of programs, light and dark](docs/images/window.png)

## Versions

<a href="docs/versions.md"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/versions-dark.svg"><img src="docs/images/versions-light.svg" alt="Version line: the newest versions of WikiHub with date and changes"></picture></a>

## What it does

- **Update all** brings every installed program to its newest version, one after the other.
- **Install**, **Start** and **Remove** for each program; the menu … also shows what is new.
- New programs appear by themselves as soon as they have a release with a setup.
- WikiHub updates itself the same way.
- The looks of the other tools, each light and dark. English and German, as Windows is set.

## Install

Run `WikiHub-Setup-<version>.exe`. It needs no administrator rights. The setup is not signed, so Windows
may warn: choose *More info*, then *Run anyway*.

**Private programs** need a sign-in with GitHub once. Install the [GitHub CLI](https://cli.github.com),
run `gh auth login` in a terminal, then choose *Check again*. Without it WikiHub shows public programs only.

## How it stays safe

- Every setup is compared with the SHA-256 that GitHub lists. Without one, or with a wrong one, it does not run.
- The sign-in stays with the GitHub CLI. WikiHub asks for it when needed, never stores it and sends it to
  `api.github.com` only.
- Before it closes an open program it asks. A program that asks about unsaved work is left open.

## Command line

| Option | Effect |
|---|---|
| `--update-all` | updates every installed program that is not open |
| `--install NAME` | installs or updates one program |
| `--remove NAME` | removes one program |
| `--quit` | closes WikiHub when everything is done |

## How a program gets into the list

Its repository belongs to `wikischwemler-ops`, and its newest release has a file `<Name>-Setup-<version>.exe`
made with Inno Setup, installed per user under the same name.

## Build

`tools\build_installer.bat` needs Rust, Python with Pillow and Inno Setup 6. The setup is then in `dist`.
