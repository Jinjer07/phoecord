# Phase 3: ledger

Spec: `docs/phase-3/ai/spec.md` · Plan: `docs/phase-3/ai/plan.md`.

Line format: `YYYY-MM-DD HH:MM | <id> | claimed / paused / resumed / blocked / review / complete | <who> | <text>`, UTC, new lines at the bottom. Decisions: a `Ruling:` line, then `python scripts/gen_decisions.py`.

2026-12-04 04:50 | -     | plan-created | Nanda/Claude | Phase 3 plan pushed to main: PDSTheme in the setup (was "Later (after 1.0)" in docs/ROADMAP.md, ruling 2026-11-28 in the Phase 2 ledger), split into 3.1.1–3.1.5; starts after v1.0
Ruling: PDSTheme in the setup moves to Phase 3 (after v1.0) as task 3.1, owned by ken for the UI and the RE and by Nanda for everything else (owner Nanda, 2026-12-04, "перенеси в этап 3 и назначь на Ken и Nanda. Ken - UI, RE. Nanda - Все иное" (translated: "move it to phase 3 and assign it to Ken and Nanda. Ken: UI, RE. Nanda: everything else")) — why: the owner's call; the task had no owner — risk: none
Ruling: Phase 3 gets its own plan folder, docs/phase-3/, shaped like Phase 2's, committed straight to main (owner Nanda, 2026-12-04, "сразу в main создай этап 3 и папку по аналогии с этапом 2" (translated: "create phase 3 and its folder straight in main, like phase 2")) — why: the owner's call — risk: none
Ruling: 3.1.3 (saving as a PhoeCord theme, the Phoenix token mapping) moves from Nanda to ken (owner Nanda, 2026-12-04, "3 1 3 тоже на ken" (translated: "3.1.3 to ken as well")) — why: the owner's call — risk: none
Ruling: 3.1.1 (the theme core in Rust) moves from Nanda to ken (owner Nanda, 2026-12-04, agreed with ken; no written quote) — why: the owner's call — risk: none
Ruling: PDSTheme's UI sounds come under its MIT licence and ship with the themes tab (owner Nanda, 2026-12-04, "сделай" (translated: "do it"), the reading made by Claude: PDSTheme's LICENSE is MIT for the whole repository and its README carves out only the bundled font, not `assets/sounds/`) — why: answers open question 1 and closes 3.1.5 — risk: the sounds' own origin is not stated; if the author says they come from elsewhere, they are taken out
2026-12-04 15:10 | 3.1.1 | claimed | Kennurken | theme core in Rust, branch feat/3-1-1-theme-core
2026-12-04 15:10 | 3.1.1 | review | Kennurken | `crates/phoecord-installer-gui/src/pds/`: `.pds.json` read and written (unknown fields kept), `pds/cssgen.py` ported, the 8 presets and the randomizer, the background image embedded as base64; the CSS of every preset and of 6 `.pds.json` fixtures equals PDSTheme's byte for byte (expected files written by PDSTheme's own Python at ef6e60d, `scripts/pds_fixtures.py`), files PDSTheme saved round-trip unchanged; a one-off check of 500 random projects against PDSTheme matched too
2026-12-04 16:00 | 3.1.1 | merged | Nanda070 | PR #282 rebase-merged
2026-12-04 17:20 | 3.1.5 | progress | Nanda070 | PDSTheme's MIT notice in `NOTICE` and `LICENSES/MIT-pdstheme.txt`, the setup's Credits line (`gui-credits-pdstheme`), the site's thanks entry (en + ru); in 0.9.0, the first release that carries the port (owner: "не позже" the release); open: the UI sounds' licence
2026-12-04 18:20 | 3.1.5 | complete | Nanda070 | the UI sounds settled: MIT (PDSTheme's licence covers them), the 11 WAVs byte for byte in `crates/phoecord-installer-gui/assets/sounds/pdstheme/` with a README, named in `NOTICE` and `LICENSES/MIT-pdstheme.txt`; the themes tab (3.1.2) plays them
