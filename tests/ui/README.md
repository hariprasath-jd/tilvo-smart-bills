# UI tests

From the repo root:

    cargo build --release -p pos_server --features demo
    cd tests/ui
    npm install
    npx playwright install chromium
    npm test

Set `TILVO_SERVER_BIN` to test a binary in another location. Build with the
`demo` feature: the tests log in with the demo accounts.

Test traffic is relayed and scripts load from `frontend/` (see `fixtures.js`), so
the suite does not test how `pos_server` serves them.

These run the frontend against `pos_server` in Chromium. They do not cover the
Tauri window, printing, or Windows 7 WebView2.
