# Tutti

*Version française : [README.fr.md](README.fr.md)*

Low-latency online rehearsal. Prototype 0.1.

## What is in `dist/`

| File | For |
|---|---|
| `tutti.exe` | Windows (WASAPI and ASIO). It needs WebView2, which is included by default in Windows 11. |
| `tutti.apk` | Android 8 and later, 64-bit phones. Installed by copying the file onto the phone. |
| `tutti-cli.exe` | Command line: device list, measurement bot, console without a window. |

## How it works

- **Relay server** (`server/`): one UDP socket, one thread, no decoding or mixing. An audio packet is sent on to the other members of the room as soon as it is read; the server keeps no audio buffer.
- **Audio**: 48 kHz mono, uncompressed 16-bit PCM, packets of 1.3 / 2.7 / 5.3 ms, each packet repeating the previous one (a single lost packet cannot be heard). About 1.6 Mbit/s upstream per input.
- **Engine** (`core/`): capture, sending, receiving, one adaptive receive buffer per musician, local stereo mix. The same on PC and on phone.
- **Interface** (`ui/web/`): a web page served on `127.0.0.1` by the application itself, identical everywhere. It draws the console and sends the user's actions; the sound never goes through it.
- **Network priority**: audio packets are marked as "voice" (DSCP). Useful on the router and above all over Wi-Fi; most Internet providers ignore this marking on the Internet.

## Features

- One rack module per musician: volume, pan, mute, solo, level, buffer status. Brown steel styling taken from JamRack (fonts embedded in `ui/web/fonts.css`, licences in `ui/fonts/`).
- Several inputs of the same sound card, each sent as a separate musician ("Audio settings").
- **Backing track**: "Load a song" accepts MP3, M4A/AAC, FLAC, WAV, AIFF, OGG Vorbis, ALAC. The file is converted to 48 kHz mono before playback, then played at the same time locally and in the room. Opus files are not read.
- Written **chat** per room.
- **Invitation**: the "Invite" button gives a message to send; the recipient pastes it under "I received an invitation", or opens the `tutti://` link if Tutti is installed.
- A random **room name** is suggested (the dice), and can be changed.
- **Video**: "Camera" button. Small pictures (192 px, about 8 per second) travel on a port and threads separate from the audio; in case of network trouble they are what gets dropped, never the sound.
- "Play alone": the server sends your own sound back, so that you can hear the real delay on headphones.

## Layout

| Folder | Role |
|---|---|
| `proto/` | packet format |
| `server/` | audio relay, video relay, administration page; no dependencies |
| `core/` | engine; audio through cpal on PC, through Oboe (low-latency AAudio) on Android |
| `ui/` | local server for the page and API; the page is in `ui/web/` |
| `app/` | desktop window and command line |
| `android/` | native library, Java activity, APK build script |

## Server (Unraid)

Folder `/mnt/user/appdata/tutti`, container `tutti`, host network.

- **UDP 4800**: audio and chat.
- **UDP 4801**: video.
- **TCP 4880**: administration, on the local network only (`http://192.168.1.10:4880/`, user `admin`, password in `.env`).

```
docker compose build && docker compose up -d
```

To play from outside, forward UDP ports 4800 and 4801 on the router to the Unraid. This has not been done.

## Building

```
cargo build --release -p tutti        # Windows, WASAPI only
build-asio.cmd                        # Windows with ASIO -> target-asio\release
bash android/build.sh                 # Android -> dist/tutti.apk
```

- ASIO requires libclang (`pip install libclang`) and Steinberg's ASIO SDK in `D:\tools\asio_sdk`. With ASIO, the input and the output must be the same card.
- Android requires the JDK, the SDK and the NDK in `D:\tools\android`. The APK is signed with a test key (`D:\tools\android\tutti-debug.keystore`): keep it, otherwise an update will not install over the old version.

Working on the page without recompiling:

```
set TUTTI_UI_DIR=D:\Tutti\ui\web
tutti-cli ui
```

then open the address shown. Add `&demo` to the address for a dummy console filled with musicians, `&demo=join` for the home screen, `&platform=android` for the phone variant, `&fakecam` to replace the camera with a test pattern.

## Known limitations

- **Sound never verified on macOS or on desktop Linux with a real sound card**: the clients there are compiled, launched and tested with bots; the macOS VM has no audio device.
- **Apple Silicon**: the universal binary contains the ARM part, tried on an M1 Mac with a local relay and bots (Opus and PCM, no loss), not yet with a real sound card.
- **Real camera not tried**: the video chain is verified with a test pattern.
- **ASIO never tried with a real interface** (built against the SDK, tested in WASAPI).
- Musicians' names and instruments are not encrypted, even in a protected room.
- Sound always goes through the relay; a direct link between musicians remains to be done.
- No per-address rate limit on the relay.
- No iOS application, no browser version.
- The Windows executables are not signed and the macOS applications are not notarised.
- Translations (20 languages) are machine-made, not proofread by native speakers.

## Languages

The interface exists in 20 languages (the same as the StemTube website): en, fr, es, de, pt-BR, it, nl, sv, pl, ru, uk, tr, ar, hi, zh, ja, ko, th, vi, id. The language follows that of the device and can be changed on the entry screen.

- One file per language in `ui/i18n/<code>.json`, `fr.json` being the reference.
- `python tools/i18n.py` checks the keys, the `{0}` placeholders and the tags, then writes `ui/web/lang.js` (embedded in the executable and the APK).
- In the page: `data-t="clé"` (text), `data-th` (tags), `data-tp` (placeholder text), `data-tt` (tooltip); in the script: `t("clé", valeurs…)`.
- The engine replies in French; `engineText` recognises its known messages (`e_…` keys) and displays them in the chosen language.
- Not translated: the `tutti-cli` log, the server's administration page, the Android fallback message shown if the engine does not start.

## Sound quality (0.4)

"Sound quality" setting in the audio settings of the home screen:

- **Automatic Opus** (default): Opus in low-delay mode (2.5 ms look-ahead), 112 kbit/s per voice in 5 ms frames.
  Each client tells the relay what it is losing on reception; when a listener loses more than 4%, the senders in the room
  drop to 80 then 56 kbit/s (10 ms frames at the last step), and go back up after a calm period.
- **Opus, highest quality**: the first step, without adaptation.
- **Uncompressed**: PCM as before (768 kbit/s per voice), for fibre or a wired local network.

With redundancy (each datagram repeats the previous frame), a single lost packet cannot be heard; beyond that, Opus
makes up the missing sound instead of leaving a gap. The relay decodes nothing: it only has to be version 0.4.
`TUTTI_QOS=0` on the relay disables the "voice" marking of packets.

Tests: `tutti-cli bot --codec opus [--kbps N] [--drop P] [--report P]`.

## Video (0.4)

The Camera button opens a floating panel with all the cameras in the room; a tap enlarges it to full screen. On PC, the
panel's ⧉ button opens it in its own window (or `tutti.exe --video`). The camera is chosen from the panel's list;
the choice is remembered, and a virtual camera (the Windows phone link) is no longer picked by default.

## Android in the background (0.4)

During a rehearsal, a foreground service (the "Rehearsal in progress" notification) keeps the application, the processor
and the Wi-Fi (low-latency mode) awake: without it, Android freezes the application as soon as it leaves the screen.

## Protected rooms (0.5)

"Protected room" switch on the home screen. Whoever creates the room draws a random key (128 bits), kept on
their device; it never goes through the relay. From it are derived the room name seen by the relay (`~` + 16 hexadecimal
digits), the "door" that the relay checks on entry, and the key that encrypts sound, chat and video end to
end (ChaCha20-Poly1305). The relay sees only the musicians' names, their addresses and unreadable packets.

Two invitations, to choose from in the "Invite" window (with the same link as a QR code):

- **link with the key** (`…&key=…`): whoever has the link gets in;
- **"I approve each entry myself"** (`…&door=~…`, offered to the creator): the link contains no secret. The guest
  asks to enter, the creator sees their name and a four-digit code (which the guest can read aloud to identify
  themselves) and accepts or refuses; the key is then sent encrypted for that device only (X25519 exchange).

Limitations: musicians' names are not encrypted; a malicious relay could interpose itself in an entry request
(not in a link with a key); 0.4 clients cannot enter a protected room. Tests: `tutti-cli newkey`,
`tutti-cli bot --key CLÉ`, `tutti-cli knock --door ~PORTE`, `tutti-cli run --key CLÉ --owner --accept-all`.

## Relay on Windows (0.5)

`tutti-relais.exe` (with `tutti-server.exe` next to it): a window that starts the relay and shows the address to give out, the
rooms and the musicians; closing it stops the relay. `relais-pare-feu.cmd` allows UDP 4800-4801 once and for all.
The same page can be reached from a browser on the computer (http://127.0.0.1:4880/, user `admin`, password
in `relais-motdepasse.txt`).

Icons: `python tools/icons.py` (Windows); `android/res/drawable/ic_fg.xml` (Android).

## macOS (0.5)

Client and relay are built on a Mac with Apple's command line tools and rustup: `sh macos/build.sh`
produces `dist-mac/Tutti.app` and `dist-mac/Tutti Relais.app` as universal binaries (Intel and Apple Silicon, macOS 10.15
minimum), signed locally, and their `.zip` archives. `tutti-cli` is in `Tutti.app/Contents/MacOS`.

These applications are not notarised by Apple: on first launch, right-click → Open (or
`xattr -dr com.apple.quarantine Tutti.app`). The settings and the relay password are in
`~/Library/Application Support/Tutti`.

## Access from the Internet (0.6)

At startup, the relay asks the router, through UPnP, to forward UDP 4800 and 4801 to it (for one hour, renewed
for as long as it runs) and reads the public address in the process. Its page (the "Tutti · relais" window, or /api/state) shows:

- "Ports opened automatically" (« Ports ouverts automatiquement »), or the reason for the failure with the steps to follow to open the ports by hand
  (exact values to enter, vocabulary of the main brands, in French or in English depending on the system);
- the address to give out for remote access and the one to give out on site;
- the case where the router has no public address of its own (address shared by the Internet provider, second router): opening
  ports will change nothing.

Without an answer from the router, the public address is requested over HTTP from api.ipify.org and then checkip.amazonaws.com.
Settings: `TUTTI_UPNP=0`, `TUTTI_PUBLIC_LOOKUP=0`, `TUTTI_PUBLIC_ADDR=nom.exemple.org` (forced address).
"The router accepted" (« La box a accepté ») does not prove that an outside musician can get in: only a test from outside proves it.

The relay gives these addresses to the clients (INFO message). Invitations written from Tutti then contain
the public address, with the local address as a fallback (`…&lan=…`): someone who is in the same house and whose router
cannot "go out and come back in" switches by themselves to the local address after four seconds.

## Desktop Linux (0.6)

A single package, `tutti_VERSION_amd64.deb` (Ubuntu 22.04 and later, Debian 12 and later), installs the client
(`tutti`), the windowed relay (`tutti-relais`, `tutti-server`) and the command line tool (`tutti-cli`), with
their menu entries and the opening of `tutti://` links: `sudo apt install ./tutti_0.6.0_amd64.deb`. The archive
`tutti-VERSION-linux-x86_64.tar.gz` contains the same programs for other distributions (you then need
WebKitGTK 4.1, GTK 3, ALSA and libxdo).

Sound: ALSA (and therefore PipeWire or PulseAudio through their ALSA layer), or JACK if a JACK server is running.

Building: `sh linux/docker-build.sh` on a machine with Docker (Ubuntu 22.04 environment described by
`linux/Dockerfile`), or `sh linux/build.sh` directly on a Linux that has the development packages listed at the top
of the script. The windows attach to the GTK container, which is necessary under Wayland.

## Public directory (0.7)

A relay and a room are private until someone decides otherwise.

- **Public relay**: in the relay's window, "Public directory" lists it where every application sees it,
  with a name and a few words. With Docker: `TUTTI_PUBLIC=1`, `TUTTI_NAME`, `TUTTI_ABOUT`, or the
  administration page (the setting is kept in `TUTTI_SETTINGS`). A private relay shows nowhere and
  none of its rooms can be public.
- **Public room**: on a public relay, the room's master (the musician who has been there longest)
  declares it public with a comment (style, who may come in), with the console's "Private room" button.
  A protected room always stays private.
- **For the musician**: "Public rooms" on the entry screen lists the relays and their rooms; one click to enter.

The directory is the relay's own program in another role (`TUTTI_DIRECTORY_LISTEN=0.0.0.0:4890`,
`server/src/directory.rs`). A public relay announces itself once a minute over plain HTTP
(`POST /announce`: name, description, port, number of musicians, public rooms); the directory lists it
under the address the announce came from, and only after reaching it with a `PROBE` datagram.
It keeps nothing on disk and forgets a relay silent for 150 s. Applications read `GET /list`.
Default address: `tutti.openmindlab.fr:80/annuaire`; `TUTTI_DIRECTORY=host:port/path` names another one
(relay and application), `TUTTI_DIRECTORY_LAN=1` makes a directory for a single network.
Messages added to the protocol: `PROBE`/`PROBED`, `ROOMINFO`, `ROOMSTATE` (see `proto/src/lib.rs`).

Limitations: no moderation of names and comments other than a list of refused addresses
(`TUTTI_DIRECTORY_BLOCK`); announces travel in clear; a public room is not encrypted.

The relay's window is in 20 languages: dictionaries in `server/i18n/<code>.json`, then
`python tools/relay_i18n.py`.

## Updates and permanent rooms (0.8)

- **Updates.** Each release carries `tutti-update.txt`, a manifest with the version and the SHA-256 of every file, signed with an Ed25519 key whose private half stays on the publisher's computer (`update/src/lib.rs` holds the public half). Clients and relays read it from the latest GitHub release at start and every six hours. A manifest that is not signed by that key, or a file whose print differs, is not installed.
- **Client.** The join screen says "Version X is available". On Windows, macOS and the Linux tar.gz, one click fetches the new version, puts it in place and starts the program again. Installed from the .deb, the click opens the download page; on Android it opens the APK in the browser and Android asks before installing.
- **Relay.** The relay's page has an "Updates" module. By default the relay updates itself when nobody is in (switch in the page, `autoupdate=0` in the settings file); with musicians in, it waits, or the keeper clicks and confirms. In Docker the relay does not replace itself: its page says a version is out, and the keeper rebuilds (`git pull && docker compose up -d --build`). A workflow (`.github/workflows/relay-image.yml`) can publish a ready-made image on GitHub's registry once Actions are enabled on the account.
- **Off.** `TUTTI_UPDATE=off` stops the program from looking for versions.
- **Publishing.** `python tools/release.py` writes the signed manifest and `SHA256SUMS.txt` from the files in `dist/`.
- **Permanent rooms.** In the relay's settings file, lines `room=name | comment` declare rooms that the public directory lists even when empty; no musician can change them.
