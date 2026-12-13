# Wordbound

<p align="center">
  <img src="icon.png" alt="Wordbound icon: white speech bubble with amber voice waveform bars" width="180" style="image-rendering: pixelated;">
</p>

Bound by words: say it to keep it.

Wordbound is a language-learning challenge mod for Sunrise, played on
Starling. Every time a new item type enters your inventory, you must
say that item's name out loud in the language you are learning, or
every copy of it is deleted. Pass once and the word is learned for
that world and language.

## Status

Version 0.1.0 is a Phase 0 spike build, not the finished mod. It
proves the plumbing on the phone:

- Microphone capture through the Sunrise Mod API at 16 kHz mono,
  with an unmistakable signal versus silence verdict in chat.
- New-item detection by client tick inventory diffing, with a join
  baseline so existing inventory does not spam.
- Item deletion by the server half of the mod in a singleplayer
  integrated world.

Speech recognition is not in yet, and the phone test is still
pending. The prompt card, scoring, difficulty presets, and learned
word persistence come after the spike gates pass.

## Commands

- `/wordbound mic`: list input devices, open the microphone for four
  seconds, and report frames, peak, RMS, and a `VERDICT: SIGNAL`,
  `VERDICT: SILENCE`, or `VERDICT: NO SAMPLES` line. Speak while it
  runs.
- `/wordbound delete`: in a singleplayer world, delete every copy of
  the held item type from your inventory. On a remote server it
  refuses cleanly and says why.
- `/wordbound status`: report integrated versus remote world, the
  world folder name, and the detection baseline size.

Picking up or crafting an item type you do not already carry prints
one `[Wordbound] New item type: ...` chat line.

## Install

Wordbound is a native Sunrise mod (`.smod`), built against game 26.3
and Sunrise revision `814d486a73389a36d02a4e5b1e04e43edd13a439`.

1. Add the `.smod` file as a local mod in the Starling Preview
   launcher (Mods page, add from local file).
2. Accept the unreviewed native mod warning, enable Wordbound, and
   use Compile if the launcher asks.
3. Watch for a microphone permission ask naming Wordbound when the
   game first starts with the mod enabled, and grant it if it
   appears.
4. Open a singleplayer world and run the commands above.

## Privacy

Microphone audio is measured on your device and never sent anywhere.
The spike build makes no network requests. The finished mod plans
exactly one network use: a one-time speech model download inside the
mod, with explicit consent and checksum verification, so recognition
can run fully offline on the device. Your voice never leaves your
phone.

## License

MIT. See [LICENSE](LICENSE).

## Credit

Inspired by the "Minecraft, but I must speak" challenge format. This
is an original implementation: no assets, code, or text from Tongue
Tied, SayIt, or Say It Right, and no affiliation with them.
