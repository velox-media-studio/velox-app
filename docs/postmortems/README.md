# Incident reports

Before fixing a fault, look here by what you see, or search for a file name: `grep -rl browse.rs docs/postmortems`.

## Look up by symptom

| What you see | Report |
| --- | --- |
| A folder that should hold videos shows only a subfolder, with no error and no note | [144](144-folder-seems-to-miss-its-videos.md) |
| The Xcode tests or a Release build fail on `main` while every check on GitHub is green | [110](110-xcode-tests-did-not-compile.md), [157](157-settings-storage-page-did-not-compile.md) |
| Lifting the finger from the seek bar plays from another frame than the small picture showed | [147](147-lifting-the-finger-plays-another-frame.md) |
| `check-apple.sh` sits at booting a simulator until its time limit, again and again | [159](159-check-script-waited-on-a-stuck-simulator.md) |

## When to write one

Write the test or lint first. Add a report as well if any of these is true:

- the same symptom is being fixed a second time;
- a check reported success without having checked the thing;
- data or finished work was lost;
- a problem report took long to get to the bottom of, and the next person would take the same wrong turns.

Everything else stays in the pull request. A report goes in the same pull request as its fix; do not write them up in batches later.

## How to write one

- The file name is the issue or pull request number and a short name: `144-folder-seems-to-miss-its-videos.md`. One report per number: if the fault comes back, add to that report.
- The sections have fixed names in a fixed order, and none is empty.
- A report is at most 5000 bytes.
- Paths start at the repository root. Under "What guards it", write `path` or `path::test_name`. A check that is only run by hand says how to run it. If nothing guards it, start the section with "No automated check."
- A named test must exist, and should have been seen to fail with the fix removed. If you did not try that, say so.
- State only what you can point to in a commit, pull request or the code. Say what was not checked.
- Add a row to the table above.

`python3 scripts/check-postmortems.py` checks names, sections, length, the table and the guards. It cannot tell whether a test still tests the failure.

## Template

```markdown
# One sentence saying what happened

- Pull requests: #number
- Files: `path`, `path`

## Symptom
## Root cause
## Dead ends
## What we do now
## What guards it

- `path::test_name` (which workflow runs it): what it watches. Seen to fail without the fix: yes / not tried.

## Not covered
## Lesson
```
