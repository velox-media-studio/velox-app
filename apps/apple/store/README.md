# App Store information

Texts and answers for App Store Connect, and `../scripts/store.py`, which sends them.

| File | Content |
|---|---|
| `metadata/<locale>/*.txt` | One field a file. `subtitle.alternates.txt` holds a second choice |
| `metadata/<locale>/icloud_paragraph.txt` | Added to the description only with `--with-icloud` |
| `categories.json`, `age_rating.json` | Categories and the answer to every age rating question |
| `availability.json` | Territories not sold in (by code), and whether new ones are added. The price is always free |
| `review_notes.txt` | Notes for App Review |
| `screenshots/` | How the screenshots and the review recording are made |

```sh
python3 apps/apple/scripts/store.py check
python3 apps/apple/scripts/store.py plan --conf asc.conf --contact contact.conf
python3 apps/apple/scripts/store.py push --yes --conf asc.conf --contact contact.conf
python3 apps/apple/scripts/store.py register-bundle-id --yes --conf asc.conf
python3 apps/apple/scripts/store.py screenshots --yes --conf asc.conf SHOTS_DIR
python3 apps/apple/scripts/store.py attach --yes --conf asc.conf review.mp4
python3 apps/apple/scripts/store.py builds --conf asc.conf
python3 apps/apple/scripts/store.py select-build --yes --conf asc.conf [BUILD]
python3 apps/apple/scripts/store.py status --conf asc.conf
python3 apps/apple/scripts/store.py submit --conf asc.conf
python3 apps/apple/scripts/store.py submit --yes-submit --conf asc.conf
```

`asc.conf` holds `KEY_ID` and `ISSUER_ID`; `contact.conf` holds `FIRST_NAME`,
`LAST_NAME`, `PHONE`, `EMAIL` and `COPYRIGHT`. Neither belongs in the repository.
`--banned FILE` adds words that `check` refuses. The key is read from
`~/.appstoreconnect/private_keys/AuthKey_<KEY_ID>.p8`.

Without `--contact`, `push` sends everything else and leaves the contact details
and copyright line alone. Review notes that still have a `TO BE FILLED IN`
placeholder are not sent.

Order for a new app: `register-bundle-id`, create the app on the website, `plan`,
`push --content-rights`, `screenshots`, `attach`, upload a build,
`select-build`, `status`, `submit`.

`push` sets the version to be released once approved. `--content-rights` declares
that the app has no third-party content. `submit` only says what it would do without
`--yes-submit`, and refuses while `status` finds something missing. The App
Privacy answers and the trader declaration are made on the website.

## Screenshots and the review recording

The films in them are made up: never use a real library, server name or address.
Build once, then take everything on simulators of their own:

```sh
xcodebuild -project apps/apple/Velox.xcodeproj -scheme Velox -derivedDataPath DERIVED \
  -destination 'generic/platform=iOS Simulator' build-for-testing
SMBSERVER="python3 -I /path/to/smbserver.py" LIBRARY_EN=... LIBRARY_ZH=... \
  apps/apple/store/screenshots/capture.sh DERIVED OUT iphone:en iphone:zh ipad:en ipad:zh record
python3 apps/apple/store/screenshots/compose.py OUT/raw OUT/shots --sheet OUT/sheet.png
```

Each library needs films the test opens by name: `Fog Harbor` and `The Seventh
Signal`, in Chinese `雾港` and `第七个信号`. The first has two subtitle tracks
(English and Español; 简体中文 and English) and lasts over an hour.

Tests: `cd apps/apple/scripts && python3 -m unittest test_store`

## Before submitting

- The description already promises HDR, the equalizer and sound effects,
  subtitle style, black bar cropping, external audio files and preview pictures
  while dragging. Confirm each one on a real device with the TestFlight build,
  and take out of every language whatever does not work.
- `status` lists nothing as missing.

While the screenshots are taken, the made-up servers ("Home NAS", "Media Box" and their Chinese names) also show up on other devices on the same network, and cannot be connected to. The script withdraws them when it finishes.
