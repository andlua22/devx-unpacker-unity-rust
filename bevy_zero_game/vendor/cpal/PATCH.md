# Local change to cpal 0.17.3

The rest of this directory is the crates.io release. `[patch.crates-io]` in the game's
`Cargo.toml` points here. Drop the directory and that entry when Bevy moves to a rodio
on cpal 0.18 or later, after checking that release for the same behaviour.

## Why

In `src/host/alsa/mod.rs` the stream worker answered POLLERR with an error and polled
again without recovering the PCM. With the PipeWire ALSA plugin, holding the audio
thread alone for 3 s was enough: it then used one whole core for good, never played
again and logged ``alsa::poll()` returned POLLERR` without end (over 140,000 lines
within the first second). Destroying the stream's PipeWire node looped the same way,
there on a failing `revents` call. By reading the code, so did a failing write.

## What

Marked `PATCH(devx)` in `src/host/alsa/`, for output and input streams:

- after an xrun or a suspend: one underrun report, `resume` if suspended, `prepare`,
  and `start` for capture;
- any other failure is reported once, and from the second attempt that moves no audio
  the worker sleeps 100 ms in between (`recovery.rs`);
- `process_output` writes once and leaves recovery to the worker. The period that hit
  an underrun is dropped.

`recovery.rs` uses only `std`; its tests run with the game's tests.

Stopping the whole process (`SIGSTOP`) does not reproduce the underrun: it stops
PipeWire's data thread in the game too. Stop the `cpal_alsa_out` thread alone with
`ptrace`. Capture and suspend were not tried on a device.
