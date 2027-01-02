# Notes for coding agents

- Technical documents are in `docs/design`; plans are in `docs/ROADMAP.md`.
- Before fixing a fault, look it up by symptom in `docs/postmortems/README.md`.
- Add a report there, in the same pull request, when a symptom is fixed twice, a check passed without checking, work or data was lost, or finding the cause took long.
- GitHub does not run the Xcode tests or build Release. After changing `apps/apple`, run `scripts/check-apple.sh` on a Mac.
- A change to the layout of `crates/` or `apps/` also updates `docs/architecture.html` and both READMEs. `scripts/check-docs.py` checks this.
