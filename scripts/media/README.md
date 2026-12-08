# Media for the README and release pages

`build.sh` rebuilds the screenshots in `docs/media`, the demo GIF, the social
preview image and a 36-second promo video. Run it from the repo root:

```bash
bash scripts/media/build.sh
```

It runs the real frontend in a browser against the stand-in backend used by the
Playwright tests (`tests/support/tauriMock.ts`), with the invented demo data in
`fixtures.ts`. **Keep that data invented: no real meeting, person, client or
organisation.** The screens are Kōrero's own; recording, transcription and notes
are not running, so the media shows the interface, not measured performance.

The promo video stays out of git (it is about 4 MB and GitHub won't play it
from the repo). Drag it into the release notes or the README editor on GitHub,
which hosts it and gives it a player.
