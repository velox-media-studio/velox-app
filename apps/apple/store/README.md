# App Store information

Texts and answers for App Store Connect, and `../scripts/store.py`, which sends them.

| File | Content |
|---|---|
| `metadata/<locale>/*.txt` | One field a file. `subtitle.alternates.txt` holds a second choice |
| `metadata/<locale>/icloud_paragraph.txt` | Added to the description only with `--with-icloud` |
| `categories.json`, `age_rating.json` | Categories and the answer to every age rating question |
| `availability.json` | Territories not sold in (by code), and whether new ones are added. The price is always free |
| `review_notes.txt` | Notes for App Review; two links are still placeholders |

```sh
python3 apps/apple/scripts/store.py check
python3 apps/apple/scripts/store.py plan --conf asc.conf --contact contact.conf
python3 apps/apple/scripts/store.py push --yes --conf asc.conf --contact contact.conf
python3 apps/apple/scripts/store.py register-bundle-id --yes --conf asc.conf
python3 apps/apple/scripts/store.py screenshots --yes --conf asc.conf SHOTS_DIR
```

`asc.conf` holds `KEY_ID` and `ISSUER_ID`; `contact.conf` holds `FIRST_NAME`,
`LAST_NAME`, `PHONE`, `EMAIL` and `COPYRIGHT`. Neither belongs in the repository.
`--banned FILE` adds words that `check` refuses. The key is read from
`~/.appstoreconnect/private_keys/AuthKey_<KEY_ID>.p8`.

Without `--contact`, `push` sends everything else and leaves the contact details
and copyright line alone. Review notes that still have a `TO BE FILLED IN`
placeholder are not sent.

Order for a new app: `register-bundle-id`, create the app on the website, `plan`,
`push`, then `screenshots`.

Tests: `cd apps/apple/scripts && python3 -m unittest test_store`

## Before submitting

- The release build needs a TMDB key, or the description's posters and summaries are not true.
- Not yet in the description, waiting for confirmation on a real device: HDR
  playback, sound effects and equalizer, subtitle style, black bar cropping,
  external audio files, preview pictures while dragging, quality badges.
- Fill in the two placeholders in `review_notes.txt`.
