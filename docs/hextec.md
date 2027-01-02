# hextec

hextec is a fork of [Hex](https://github.com/anomalyco/hex) for people who run
their own speech server. Hex records, pastes, and keeps History. Your server
owns the model, the vocabulary, and the cleanup.

## What is different

- **Speech goes to your server by default**, at `http://127.0.0.1:52625/v1`.
  Change it in General › Remote dictation › Custom API, or with
  `hex settings set remote_transcription.custom.base_url <url>`.
- **The sound is sent while you talk** (Windows), so a long dictation is mostly
  read by the time you stop.
- **Settings your server takes care of are hidden** while dictation uses it:
  speech model, language, speech engine, vocabulary, words on screen, learn
  from corrections, and Clean up what I say.
- **No button to clear all history.** `hex history clear --yes` still does it.
- **Labs lists a short set.** `src/hextec.rs` names what stays. The others
  never run, and their saved switches stay as they are.
- **No self-update.** Hex's updater would replace hextec with Hex.
- **Higher limits:** two hours for one dictation (Hex: 30 minutes), no 25 MiB
  limit on a recording sent to your server, and no size limit on the recordings
  History keeps (Hex: 512 MiB).

The app still calls itself Hex and uses Hex's settings folder, so it installs
over Hex and keeps your settings.

Meetings and Annotate still use a speech model inside Hex, unless you route
Annotate to your server. The first run still offers to download that model.

## The server's side

Your server needs OpenAI's transcription endpoint, which takes the whole
recording:

    POST /v1/audio/transcriptions    multipart form with file and model -> {"text": "..."}

To get the sound while you talk, it also has these. Sound is 16-bit
little-endian, 16 kHz, mono, without a header.

    POST   /v1/dictations                        -> {"id": "..."}
    POST   /v1/dictations/{id}/audio             the next samples
    POST   /v1/dictations/{id}/finish?samples=N  -> {"text": "..."}
    DELETE /v1/dictations/{id}                   the dictation was cancelled

- `N` is the length of the finished recording. Drop any samples after it: a
  little sound can arrive from after the stop.
- If any of these fails or is missing, hextec sends the whole recording to
  `/v1/audio/transcriptions` instead, so a dictation is never lost to them.
- A saved API key is sent as `Authorization: Bearer <key>`, and custom headers
  are sent too.

The code is `src/transcription/remote/live.rs`.

## Building for Windows from Linux

`scripts/build-hextec-windows.sh` sets up the tools on a Debian 13 machine and
builds `hex.exe`. It needs about 15 GB of disk.

## Taking Hex's changes

    git fetch upstream && git merge upstream/dev

Every choice hextec makes is behind `hextec::FORK`, which is off in tests, so
Hex's own tests keep passing and most merges are clean.
