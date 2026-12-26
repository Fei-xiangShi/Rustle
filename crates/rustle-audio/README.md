# Playback effects

`StartCause::mode` in the desktop playback machine resolves the two independent
preferences. A preload is a source, not permission to overlap tracks.

| Action | Fade in/out off | Fade in/out on |
| --- | --- | --- |
| Start, pause, resume | Immediate | 300 ms transport envelope |
| Manual replacement | Direct | Fade out, then fade in; no overlap |
| Natural end, Automix off | Play to actual end | Same, no new startup fade |
| Natural end, Automix on | Planned overlap when possible | Same |

An unavailable analysis, a low-confidence plan or an unusable entry can fall
back to a five-second equal-power crossfade **only** with Automix enabled.
Without a ready source or enough track length, wait for the normal end event.
This is not a sample-accurate gapless playback guarantee.

## Signal path

Each decoder owns its normalization gain, Automix loudness anchors, bass
automation, transition envelope and end marker. The track player applies speed
before mixing at the output format. There is one master per open device:

```text
tracks → sum → preamp → ten-band EQ → transport → volume → soft clip → analyzer → device
```

Disabling EQ bypasses its preamp without erasing the saved value. Normalization
selects between raw and normalized gain targets, including for already prepared
tracks. Missing loudness data means unity gain until analysis is available on
a subsequent load. Peak protection is always active after summing. The spectrum
is a post-volume tap, independent of the offline Automix analyzer.

## Ownership

- The desktop owns queue selection and retains the start cause through async
  resolution and preload fallback. Only the audio actor promotes a scheduled source.
- An Automix revision changes on each enable/disable edge. Odd revisions allow
  overlap; a plan must also match the current revision and playback generation.
  EQ and normalization changes do not invalidate plans.
- Pause and buffering suspend both players. Transport ramps never overwrite
  track transition envelopes. Seek retires the outgoing player. Device recovery
  restores only the current track and its still-valid loudness anchors.
- `AudioProcessingChain::effects()` exposes the actor's latest transition phase,
  fallback reason and gain targets. Gain targets are not instantaneous peak readings.

Run `cargo test -p rustle-audio --lib` for headless sample and lifecycle tests and
`cargo test -p rustle --lib playback_machine` for queue and policy tests.
