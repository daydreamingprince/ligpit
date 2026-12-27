# Older Money page: usage inventory

Snapshot for the `MONEY_PAGE` switch in `src/features/moneypage/on.ts`. Nothing was deleted as part of this inventory.

## Current state: `MONEY_PAGE = false`

- `src/features/shell/places.ts` leaves `money` out of `ENABLED_PLACES` (and therefore `PLACES` and `PLACE_KEYS`). Production has no Money button or shortcut. `ALL_PLACES` still contains Money for development.
- `src/App.tsx` still imports the old `MoneyPage` and renders it when `place === 'money'` and `!MONEY_PAGE`. This branch is reachable only in development:
  - `src/dev/scenes.ts` gives seven scenes `place: 'money'` via the `moneyPage` helper: `money`, `money-empty`, `money-first`, `money-large`, `money-year`, `money-year-large`, `money-paper`. They pass `moneyDemo` scenarios and use old-page selectors in some `after` hooks (`keyOn('y')`, `[data-line="PHP/Eating out/Kopi Alon"]`).
  - `src/dev/main.tsx` opens those scenes through `<App dev devPlace={scene.place} />`, so development still shows the old page while the switch is off.
- `src/features/moneypage/on.ts` is false, and `src/App.test.tsx` checks that no Money button, shortcut or page is reachable in the app while it is off.
- `e2e/qr-view.e2e.ts` checks the keys card has no Money entry while the switch is off.

## When the switch is turned on

- `src/features/shell/places.ts` enables `money`; Money gets its button/shortcut in the header.
- `src/App.tsx` renders the new `MoneyBook` when `MONEY_PAGE` is true. The old `MoneyPage` render branch, and its static import, become unreachable/dead.
- The same `src/dev/scenes.ts` names still exist with `place: 'money'`. In development they would then render the new `MoneyBook` through `App`, with the old scenario data and old `after` hooks (for example the old `[data-line="..."]` selector and `keyOn('y')` are stale for the new page).
- `e2e/moneypage.e2e.ts` already intercepts the switch as true for its own new-page tests; `src/features/moneypage/switch.test.tsx` mocks it true and tests `App` with the new page.

## Old-page-only deletion candidates

These frontend files are used only by the old `MoneyPage` (plus its own test) and can be removed when the switch is on and the old branch/import is removed:

- `src/features/money/MoneyPage.tsx`
- `src/features/money/moneyStore.ts` (old `money_list` / `money_set_currency` store)
- `src/features/money/totals.ts`
- `src/features/money/Receipt.tsx`
- `src/features/money/Questions.tsx`
- `src/features/money/Behind.tsx`
- `src/features/money/Year.tsx`
- `src/features/money/Thread.tsx`
- `src/features/money/MoneyPage.test.tsx`

Additional cleanup tied to the old page:

- `src/App.tsx`: remove the `MoneyPage` import and the `!MONEY_PAGE` render branch (and collapse the `MONEY_PAGE` condition if desired).
- `src/features/money/money.test.ts`: the `describe('totals')` block and imports of `moneyDemo` and `totals.ts` are old-only; the `amounts` tests and trailing `parseTyped` test should stay.
- `src/dev/scenes.ts`: remove the `moneyPage` helper and the seven old `money`-prefixed scenes (or replace/migrate them deliberately to new-page scenes). The `amount-*` and `filed-amount-*` scenes belong to `Sentence`/`MoneyMenu`, not the old page, and should stay.
- `src/features/keys/keys.test.tsx`: remove `MoneyPage.tsx` from the own-screens listener list once the file is deleted (`keys.ts` itself matches the shared `.money` place and already supplies the new Money keys card in development).
- `e2e/money.e2e.ts`: targets `/dev.html?scene=money` and old selectors/classes (`.rc`, `.money-scroll`, `.year-strips`, `.year h2`, `.behind-paper`); the Money shortcut loop is also affected when the Money key changes. Its amount-sentence tests stay with `MoneyMenu`.
- `e2e/access.e2e.ts`: old `money`, `money-empty`, `money-year`, `money-paper` entries in scene lists and `waitScene`, plus old-content checks using `.rc-line`, `.year-strips`, `.ask-code`, `Hide amounts`, `Show as table` and `.behind-paper`.
- `e2e/text-grows.e2e.ts`: old `money*` scene entries and `.year-strips` / `.behind-paper` waits.
- `src/lib/ipc.ts`: `MoneyData`, `MoneyPaper`, `moneyList` and `moneySetCurrency` are old-page IPC definitions; check whether any other consumer remains before deleting them. The Rust commands `money_list` and `money_set_currency` (in `src-tauri/src/commands/files.rs` / `lib.rs`) and their fake-core implementations/tests are backend cleanup beyond this frontend inventory, not candidates to delete here.

## Shared files and code to keep

- `src/features/money/money.ts`: formatting, currency, minor-unit and parsing helpers used by `MoneyMenu`, the new `MoneyBook`/ledger/sheet/Settle, the desk paper model and fake core.
- `src/features/money/MoneyMenu.tsx`: used by `Sentence.tsx`, `FiledSentence.tsx` and the old `Questions.tsx`; keep for the desk filing sentence.
- `src/features/money/money.css`: used by `MoneyMenu.tsx` and `MoneyBook.tsx` (and currently old `MoneyPage`). Keep after removing old-page rules if desired.
- `src/features/money/sentence.test.tsx`: belongs to `Sentence`/`MoneyMenu`, not the old page.
- `src/dev/moneyDemo.ts` and `src/dev/moneyDemo.test.ts`: `fakeCore.ts` defaults to `moneyDemo([])` and the new-page scenario module uses the same demo data shape; keep unless fake-core fixtures are migrated.
- `src/dev/MoneyPageHost.tsx`, `src/dev/moneyPageScenes.ts`, `src/dev/main.tsx`'s `MONEYPAGE_SCENES` route, and `e2e/moneypage.e2e.ts`: these exercise the new `MoneyBook` directly (or with the switch intercepted true) and are not old-page consumers.
- `src/features/moneypage/*`: the new page, ledger, sheet, receipt, settle and tests.
- `e2e/filed-money.e2e.ts` (`filed-amount*` scenes) and the `amount-*` scenes in `src/dev/scenes.ts` test `MoneyMenu`/filing-sentence amounts, not the old page.

## Tests and checks that mention the old page

- `src/features/money/MoneyPage.test.tsx` (delete with old page).
- `src/features/keys/keys.test.tsx` (listener list includes `MoneyPage.tsx`; update when deleting).
- `src/features/moneypage/switch.test.tsx` (App with switch on; new page).
- `src/App.test.tsx` (Money hidden while switch off; still valid).
- `e2e/money.e2e.ts`, `e2e/access.e2e.ts`, `e2e/text-grows.e2e.ts` (old scene names/selectors; update or remove only when the old page scenes are removed).
- `src/dev/fakeCore.actions.test.ts` exercises `moneySetCurrency` / `money_list` behavior matching the old page commands; keep the backend/fake commands until that cleanup is scoped separately.

No files were deleted or changed for this inventory; it only records what remains tied to the older page.
