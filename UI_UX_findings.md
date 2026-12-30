# Tilvo Smart Bills: UI/UX scan

Commit 8967e40 (v2.0.2), demo server in Chromium. Not covered: the Tauri window,
printing, Windows 7 WebView2, and most Add/Edit, supplier and refund dialogs.

## Reproduced

| # | Severity | Problem | Suggested fix |
|---|----------|---------|---------------|
| 1 | Critical | Checkout opened with F8 leaves focus on the product card behind it. Enter adds another unit. Screen shows Rs. 460, UPI sale bills Rs. 920. Cash fails with "tendered is less than grand total". | `openModal` (app.js:350): move focus into the dialog, make the app behind `inert` (plus a focus trap for WebView2 versions without it); freeze the cart during checkout. |
| 2 | High | Clear empties the bill with no confirmation (app.js:6172). | Confirm, or offer Undo. |
| 3 | High | Reloading loses the unfinished bill. | Save the cart to localStorage and restore it. |
| 4 | High | Clicking outside a dialog discards typed data (app.js:6007). | Ignore backdrop clicks on forms with changes. |
| 5 | Medium | Unknown barcode + Enter gives no message (app.js:6017). | Show "No product for this code" and select the text. |
| 6 | Medium | Dialogs have no `role="dialog"` / `aria-modal`; toasts have no `aria-live`. | Add them in `openModal` and `toast`. |
| 7 | Medium | Search, date and discount fields have no label; 9 of 12 fields in Edit Product are not linked to one. | Add `for=` or `aria-label`. |

## Seen in testing, cause not confirmed

- Against `pos_server`, Chromium sometimes waited 7-45 s for `app.js`, and some API
  calls got no reply, leaving the product grid empty. `curl` did not reproduce it.
  It may be specific to the test machine. Check it on real hardware in browser mode.
- `loadCoreData` (app.js:870) has no loading state, timeout or retry.

## Minor

- Customer search does not discard out-of-order replies (reproduced only by
  forcing the order).
- At 800x600 (below the desktop minimum of 1024x680) tables are cut off on the
  right and Pay is below the fold.

---

## Prompt for Gemini / Antigravity

Work in this repo. First apply `tilvo-ui-tests.patch` with `git apply`, then follow
`tests/ui/README.md` and confirm the suite passes. Read `UI_UX_findings.md`.
Fix items 1-5, one commit each. After each fix, delete the matching `test.fail()`
line in `tests/ui/known-bugs.spec.js` and run the whole suite. Keep the frontend
ES2019 and dependency-free (Windows 7 WebView2 109). Do not weaken a test to make
it pass. Do not push; show me the diff.
