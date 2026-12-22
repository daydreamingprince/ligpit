# Ligpit design resources

Vetted 2026-11-18. Licenses and links rechecked 2026-12-22. Every verdict is preserved unchanged; current differences are recorded in each row.

Rules for every resource: **$0 only**; verify LICENSE files at point of use; **study, never copy**; React libraries render in HTML outside any Phaser/Three.js canvas.

All URLs below returned HTTP 200 on 2026-12-22 unless a row notes otherwise. "Checked" URLs are the primary license or page sources read on 2026-12-22.

## ADOPT

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| Arc UI — https://uiarc.dev | **ADOPT** — MIT, React 19/TS/Vite, CSS modules; ignore Pro; customize tokens; avoid gratuitous motion. | MIT confirmed at https://github.com/kuratlielia/uiarc/blob/main/LICENSE. Repo `package.json` confirms React 19, TypeScript and CSS modules, but its own dev tooling uses Next 16 rather than Vite; the README says the components work in Next.js and Vite. Pro/pricing page exists; ignored. Verdict unchanged. |

## ADOPT SELECTIVELY

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| Bencho — https://bencho.dev | **ADOPT SELECTIVELY** — MIT free microinteractions, sounds.ts Web Audio. | LICENSE at https://github.com/cabralorenzo/bencho/blob/main/LICENSE is the MIT text plus a carve-out for the Bencho name, goat mark and site photographs (GitHub reports NOASSERTION). `sounds/sounds.ts` contains 30 Web Audio API sounds with no audio files; README now states 44 blocks and 30 sounds. Verdict unchanged. |
| ReUI — https://reui.io | **ADOPT SELECTIVELY** — MIT primitives; avoid the account-gated proprietary "free" templates; needs Tailwind. | Root LICENSE.md is MIT (https://github.com/keenthemes/reui/blob/main/LICENSE.md). https://reui.io/legal/license confirms the free templates need a free ReUI account, are Licensed Materials on the Personal tier, and are not MIT. Tailwind/shadcn stack confirmed in the README. Verdict unchanged. |
| Emil Kowalski Skills — https://github.com/emilkowalski/skills | **ADOPT SELECTIVELY** — MIT. | MIT confirmed at https://github.com/emilkowalski/skills/blob/main/LICENSE. Verdict unchanged. |
| Impeccable — https://github.com/pbakaus/impeccable | **ADOPT SELECTIVELY** — Apache-2.0; set `IMPECCABLE_LIVE_COPY_AGENT=chat` or `off` before startup, keep live mode local, because its Apply can invoke local CLIs with approval/sandbox bypass. | Apache-2.0 confirmed at https://github.com/pbakaus/impeccable/blob/main/LICENSE. The README changed since vetting: it now says Apply sends staged copy edits only to the chat agent in live mode and never starts an agent CLI on its own, and `IMPECCABLE_LIVE_COPY_AGENT=off` turns Apply off. It also documents catalog/telemetry/update network calls (`IMPECCABLE_OFFLINE=1`, `DO_NOT_TRACK=1`, `IMPECCABLE_NO_UPDATE_CHECK=1` opt-outs) and hooks that run outside model approval. Keep live mode local; for Ligpit's offline rule use static rules only or the offline flags. Verdict unchanged. |
| Stageshow — https://github.com/benjitaylor/skills | **ADOPT SELECTIVELY** — MIT; marketing visuals only. | MIT confirmed at https://github.com/benjitaylor/skills/blob/main/stageshow/LICENSE. The license lives inside `stageshow/`, so GitHub's repo-level license field is null. README describes faux product UI stills, feature cards, cursor demos and bento grids: marketing visuals only. Verdict unchanged. |
| Anatomy — https://github.com/wheresryan22/anatomy | **ADOPT SELECTIVELY** — MIT; explainer figures. | MIT confirmed at https://github.com/wheresryan22/anatomy/blob/main/LICENSE. README confirms interactive explainer figures. Verdict unchanged. |
| Inspo — https://github.com/Nutlope/inspo | **ADOPT SELECTIVELY** — MIT; generic queries only, since hosted searches reach its servers; never a deployed dependency. | MIT confirmed at https://github.com/Nutlope/inspo/blob/main/LICENSE. README confirms the hosted MCP endpoint at https://inspomcp.dev/api/mcp and Together AI embeddings. Generic queries only; never ship it. Verdict unchanged. |

## OCCASIONAL

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| Grainient — https://grainient.supply | **OCCASIONAL** — paid, so reference only. | Pricing page shows paid plans ($59/year, $299 lifetime) with a commercial license. Paid confirmed; reference only. Verdict unchanged. |

## REFERENCE — do not copy

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| Budarina Works — https://works.budarina.design | **REFERENCE, do not copy** — no reuse license. | Served HTML is a small JS shell with no license text; no reuse license found. Verdict unchanged. |
| Budarina — https://budarina.design | **REFERENCE, do not copy** — free preview only. | Current site sells courses and products with preview/login; no reuse license found. Verdict unchanged. |
| MengTo Skills — https://github.com/MengTo/Skills | **REFERENCE, do not copy** — MIT; adapt the SKILL/ARTICLE/REFERENCES split, no blanket install. | MIT confirmed at https://github.com/MengTo/Skills/blob/main/LICENSE. Tree has 310 `SKILL.md` files, 47 `references`/`REFERENCES` paths and 3 `ARTICLE.md` files; adapt the structure, do not install the collection. Verdict unchanged. |
| OpenDesign — https://github.com/nexu-io/open-design | **REFERENCE, do not copy** — Apache-2.0, free desktop app only. | Apache-2.0 confirmed at https://github.com/nexu-io/open-design/blob/main/LICENSE; `apps/desktop` exists. README now also promotes paid cloud plans and credits; stay on the free desktop app only. Verdict unchanged. |
| Context7 — https://context7.com | **REFERENCE, do not copy** — read fresh official docs at point of use. | Site live; no package or license dependency. Read current official docs at point of use. Verdict unchanged. |

## EXPERIMENT ONLY

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| PixelUI — https://pixelui.dev | **EXPERIMENT ONLY** — free tier needs a visible link, so it cannot ship. | LICENSE at https://github.com/ikislay/pixel-ui/blob/main/LICENSE is MIT + Commons Clause v1.0 + Attribution: any project shipping it must include a visible link to https://pixelui.dev, and the license bars selling, sublicensing or redistributing the components. Cannot ship in Ligpit. Verdict unchanged. |

## REJECTED

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| HorizonX — https://horizonx.so | **REJECTED** — recurring cost, restrictive license. | Site shows a subscription from $24.99/month (monthly or yearly, cancel anytime) with a commercial license tied to membership. Matches vetting. Verdict unchanged. |
| uberdesigner — https://uberdesigner.ai | **REJECTED** — hidden identifiers in copied prompts, noncommercial free tier. | Site confirms a free account covers personal use only, while commercial and client work need a paid plan (page showed $119/year). Hidden identifiers in copied prompts were not re-verified: that needs account use, which is out of scope. Verdict unchanged. |
| Animate UI — https://animate-ui.com | **REJECTED** — custom license bars selling/redistributing. | LICENSE.md at https://github.com/imskyleen/animate-ui/blob/main/LICENSE.md is MIT + Commons Clause: use is allowed in an app, site or product, but the components may not be sold or redistributed in their original form, alone or in a bundle. Verdict unchanged. |

## BROWSING ONLY — not dependencies

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| noth.in — https://noth.in | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| Solid Glass — https://github.com/deeplethe/solid-glass | **BROWSING ONLY, not a dependency** — MIT. | MIT confirmed at https://github.com/deeplethe/solid-glass/blob/main/LICENSE. Browsing only. Verdict unchanged. |
| postspark.app — https://postspark.app | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| transitions.dev — https://transitions.dev | **BROWSING ONLY, not a dependency** — license unverified. | Repository now has a custom LICENSE at https://github.com/Jakubantalik/transitions.dev/blob/main/LICENSE (GitHub reports NOASSERTION): tooling is MIT, transitions and skills may be used in products, redistributing the library as a competing product is barred, and Pro/Agent features are paid. Not an OSI license and still not a dependency. Verdict unchanged. |
| posts.design — https://posts.design | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| hyperframes.heygen.com — https://hyperframes.heygen.com | **BROWSING ONLY, not a dependency** — Apache-2.0, needs account. | Apache-2.0 confirmed at https://github.com/heygen-com/hyperframes/blob/main/LICENSE. Site says HyperFrames Studio needs a free HeyGen account to sign in (free plan has credits; Pro is $25/month). Browsing only. Verdict unchanged. |
| landdding.com — https://landdding.com | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| footer.design — https://footer.design | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| cta.gallery — https://cta.gallery | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| styles.refero.design — https://styles.refero.design | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| recent.design — https://recent.design | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| awwwards.com — https://awwwards.com | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| 60fps.design — https://60fps.design | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |
| jiro.build — https://jiro.build | **BROWSING ONLY, not a dependency.** | Site live; no license audit. Verdict unchanged. |

## LANDING PAGE CRAFT — study, never copy

| Resource | Original verdict and note (2026-11-18) | Recheck (2026-12-22) |
| --- | --- | --- |
| scrolltide.co — https://scrolltide.co | **LANDING PAGE CRAFT** — study pacing and polish, never copy. | Site live; no reuse license audited. Study only. Verdict unchanged. |
| tryalcove.com — https://tryalcove.com | **LANDING PAGE CRAFT** — study pacing and polish, never copy. | Site live; no reuse license audited. Study only. Verdict unchanged. |
| tryklack.com — https://tryklack.com | **LANDING PAGE CRAFT** — study pacing and polish, never copy. | Site live; no reuse license audited. Study only. Verdict unchanged. |
| trycanape.com — https://trycanape.com | **LANDING PAGE CRAFT** — study pacing and polish, never copy. | Site live; no reuse license audited. Study only. Verdict unchanged. |

## RELEASE RULES

- Semantic versions: `vMAJOR.MINOR.PATCH`.
- Git tags must match the released version.
- Publish installers through GitHub Releases.
- Commit messages and code comments are human-readable, plain, and public-facing.
