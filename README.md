<div align="center">

<img src="src-tauri/icons/icon.png" alt="Tilvo Smart Bills logo" width="88" height="88" />

# Tilvo Smart Bills

**Offline-first Indian GST Retail POS built in Rust — fast, encrypted, and engineered for Windows 7 SP1 through Windows 11.**

[![Latest Release](https://img.shields.io/github/v/release/hariprasath-jd/tilvo-smart-bills?color=0d7a5f&label=release&style=flat-square)](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/latest)
[![Build Status](https://img.shields.io/github/actions/workflow/status/hariprasath-jd/tilvo-smart-bills/build-win7.yml?branch=main&label=win7%20build&style=flat-square)](https://github.com/hariprasath-jd/tilvo-smart-bills/actions/workflows/build-win7.yml)
[![Platform](https://img.shields.io/badge/platform-Win%207%20SP1%20%7C%208.1%20%7C%2010%20%7C%2011%20%7C%20Linux-1d4ed8?style=flat-square)](#windows-7-sp1-compatibility)
[![Rust](https://img.shields.io/badge/rust-1.77.2%20(static%20CRT)-b7410e?style=flat-square)](#building--testing-from-source)
[![Encryption](https://img.shields.io/badge/database-AES--256--GCM%20%2B%20DPAPI-0f172a?style=flat-square)](#security--encryption)
[![Tests](https://img.shields.io/badge/tests-189%20passing-0d7a5f?style=flat-square)](#building--testing-from-source)

[Website](https://hariprasath-jd.github.io/tilvo-smart-bills/) · [Download v3.0.1](#-download-latest-release-v301) · [Screenshots](#-screenshots) · [Features](#-key-features) · [Roles](#-role-based-access-control) · [Security](#-security--encryption) · [Build from Source](#-building--testing-from-source)

</div>

---

## Overview

**Tilvo Smart Bills** is a standalone, single-executable retail billing and inventory application designed for shops that need **zero cloud dependency**, **rock-solid GST math**, and **encrypted local storage**—even on older 32-bit and 64-bit **Windows 7 SP1** PCs without installing VC++ Redistributables or external runtimes.

- **Zero External DLLs:** Statically linked MSVC CRT (`+crt-static`) verified on every CI release build.
- **Zero Cloud Required:** Runs 100% offline with bundled SQLite running entirely in RAM and persisted via **AES-256-GCM**.
- **Exact Paise Accounting:** Every rupee, discount, tax split, and round-off is computed in integer paise (`i64`).
- **Desktop App Experience:** Silent GUI launch (`no console window`), automatic **Desktop & Start Menu shortcuts** on Windows 7/8/10/11 (OneDrive-safe), and locked browser chrome.

---

## Download Latest Release (`v3.0.1`)

> All Windows executables are native static-CRT builds audited in CI for **zero `VCRUNTIME` / `MSVCP140` / `UCRT` imports** and an embedded app icon. Download the `.exe` directly (or `.zip` if your browser flags raw executables).

| Edition | Architecture | Standalone `.exe` | Portable `.zip` | Pre-Loaded Data |
| :--- | :--- | :--- | :--- | :--- |
| **Main Retail** | Windows **64-bit (`x64`)** | [TilvoSmartBills.exe](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills.exe) | [TilvoSmartBills-win7-x64.zip](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills-win7-x64.zip) | None — launches **Setup Wizard** |
| **Main Retail** | Windows **32-bit (`x86`)** | [TilvoSmartBills-x86.exe](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills-x86.exe) | [TilvoSmartBills-win7-x86.zip](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills-win7-x86.zip) | None — launches **Setup Wizard** |
| **Demo Sandbox** | Windows **64-bit (`x64`)** | [TilvoSmartBills-Demo.exe](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills-Demo.exe) | [TilvoSmartBills-Demo-win7-x64.zip](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills-Demo-win7-x64.zip) | 18 sample SKUs, 3 customers |
| **Demo Sandbox** | Windows **32-bit (`x86`)** | [TilvoSmartBills-Demo-x86.exe](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills-Demo-x86.exe) | [TilvoSmartBills-Demo-win7-x86.zip](https://github.com/hariprasath-jd/tilvo-smart-bills/releases/download/v3.0.1/TilvoSmartBills-Demo-win7-x86.zip) | 18 sample SKUs, 3 customers |

On first run, **Tilvo Smart Bills** automatically creates **Desktop** and **Start Menu (Programs)** shortcuts and registers `App Paths` so you can find it directly from Windows Search on Windows 7, 8.1, 10, and 11.

> **Demo Sandbox Default Credentials** *(not compiled into Main Retail builds)*:
> `admin` / `admin123` (Store Owner) · `cashier` / `cashier123` (Cashier) · `suadmin` / `suadmin123` (Super Admin)

---

## Screenshots

### Billing Terminal (Active Cart, Held Bill Tab & Live GST Summary)
![Tilvo Smart Bills Billing Terminal](docs/screenshots/02-billing-pos.png)

### Receipt Preview & A4 Tax Invoice Printing
<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/03-bill-preview-80mm.png" alt="80mm Thermal Bill Preview" />
      <br /><sub><b>Pre-Payment 80mm / 58mm Thermal Preview</b> (toggleable)</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/04-invoice-a4.png" alt="A4 GST Tax Invoice" />
      <br /><sub><b>A4 GST Tax Invoice</b> (HSN summary, Place of Supply, amount in words)</sub>
    </td>
  </tr>
</table>

### Buying Stock & Supplier Accounts
<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/12-stock-in.png" alt="New Stock-In Bill with products, transport cost and part payment" />
      <br /><sub><b>Stock-In Bill</b> (scan or search products, discounts, transport cost, part payment)</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/13-supplier.png" alt="Supplier account with bills and balance due" />
      <br /><sub><b>Supplier Account</b> (products, bills, payments and balance due)</sub>
    </td>
  </tr>
</table>

### Daily GST Reports & Shop Appearance
<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/07-reports.png" alt="Daily Sales and GST Reports" />
      <br /><sub><b>Daily Sales & GST Reports</b> (Sales, Expenses, Net Cash Flow, Slabs & HSN)</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/09-appearance.png" alt="Settings Appearance Tab" />
      <br /><sub><b>Appearance & Display</b> (theme, colour, text size, app size and layout, per user)</sub>
    </td>
  </tr>
</table>

### Super Admin Operations (Encrypted Backups & Structured Logs)
<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/10-su-admin-backups.png" alt="Encrypted Backups and Restore" />
      <br /><sub><b>Backup & Restore</b> (daily encrypted backups, backup password, password-protected restore)</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/11-su-admin-logs.png" alt="User Activity Log" />
      <br /><sub><b>User Activity Logs</b> (who did what, and when; beside application logs and error reports)</sub>
    </td>
  </tr>
</table>

<details>
<summary><b>More Screenshots</b> (Login, Invoices, Inventory, Expenses)</summary>
<br />
<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/01-login.png" alt="Clean Login Screen" />
      <br /><sub><b>Login Screen</b> (minimal, zero autofill clutter)</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/05-invoices.png" alt="Invoices List" />
      <br /><sub><b>Sales Invoices</b> (Paid, Refunded, Repurchased badges & Credit Notes)</sub>
    </td>
  </tr>
  <tr>
    <td width="50%" align="center">
      <img src="docs/screenshots/06-inventory.png" alt="Inventory and Stock Management" />
      <br /><sub><b>Inventory & Stock</b> (sort by any column, filters, column chooser, CSV import/export)</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/screenshots/08-expenses.png" alt="Shop Expenses Tracker" />
      <br /><sub><b>Shop Expenses Tracker</b> (part payments, balance due, category filters)</sub>
    </td>
  </tr>
</table>
</details>

---

## Two Editions (One Source Tree)

| Edition | Cargo Feature | Data Directory (Windows) | Data Directory (Linux) | Behavior |
| :--- | :--- | :--- | :--- | :--- |
| **Main Retail** | *(default)* | `%LOCALAPPDATA%\TilvoSmartBills\` | `~/.local/share/TilvoSmartBills/` | Starts clean with **no sample data**. Runs a one-time **Initial Store Setup Wizard** to create store profile and Admin owner account. |
| **Demo** | `--features demo` | `%LOCALAPPDATA%\TilvoSmartBillsDemo\` | `~/.local/share/TilvoSmartBillsDemo/` | Completely isolated database pre-loaded with sample retail data and a visible **`DEMO`** badge. |

---

## Key Features

### New in the Redesign
- **New Look:** Every screen is rebuilt with one clean design, soft motion, and light and dark themes. Motion can be turned down or off.
- **Better Lists:** Click a column name to sort. **Filter**, **Columns** and pages work the same way in every list, and each PC remembers your columns.
- **Own Calendar:** The same light date picker everywhere, with month and year jump and full keyboard use.
- **Quick Category Bar:** Arrow buttons bring hidden categories into view on the Billing screen.
- **Clear GST Options:** Tax type (`CGST + SGST` or `IGST`) and price options (`Incl. GST`, `No GST`) are two separate controls in the cart.
- **More Safety:** Backup password, restore on a new PC from the first setup screen, auto-lock, own password change under **Settings → My Account**, and limits on what a cashier can change.

### Billing & Checkout
- **USB Barcode Scanner Ready:** Scan or type SKU/barcode and press `Enter` to instantly add items.
- **Custom Weight & Decimal Quantities:** Enter exact weights/units directly in the cart (dimension-checked for `kg`/`g`/`L`/`ml` vs `pcs`).
- **Same-Page Held Bill Tabs:** Park active carts (`F4`) and switch between `+ New Bill` and parked tabs right above the cart — unsaved carts auto-park instead of being lost.
- **Inline Customer Creation & Credit Tracking:** Click **`+ New`** beside the customer dropdown to add GSTIN/state-code customers mid-bill. Click any customer row to open their purchase history, unpaid balance, and **installment payments**.
- **Pre-Payment Bill Preview:** Review a live **58mm / 80mm / A4** draft invoice before collecting payment *(toggleable in Settings)*.
- **Multi-Mode & Idempotent Payments:** Cash (with quick-cash presets, strict validation, and change return), UPI, Card, Split, Partial/Credit payments, and `client_request_id` idempotency to prevent duplicate bills.
- **Backdated Invoices (Admin):** Create bills for previous open dates up to **3 months** back.
- **Invoice Editing, Void, Partial Returns & Repurchase:**
  - **Void (Same Open Day):** Cancels an invoice with no credit note, reverses collected payments, restores stock, and stamps `VOIDED` on receipts.
  - **Partial Item Returns & Full Refunds:** Return selected item quantities (`sale_returns` + `sale_return_items`), issue sequential credit notes (multiple per invoice allowed), choose payout method (`cash` / `upi` / `card` / `bank`), and restore stock accurately.
  - **Staff Refund Requests:** Cashiers submit full or partial refund requests; Admins review the pending queue under **Invoices → Refund Requests** to **Approve** or **Reject**.
  - **Repurchase:** Admin can repurchase refunded bills into a new sequential invoice linked to the original.

### Exact Indian GST Engine (`crates/pos_core/src/gst.rs`)
- Integer **paise (`i64`)** and exact **`i128` rational arithmetic** with checked overflow guards — zero floating-point rounding drift.
- Supports **0%, 3%, 5%, 18%, 40%** and the older **12%, 28%** slabs (any rate up to 40% through CSV import) and HSN codes, with round-off to the nearest rupee. The store setting is the default, and the **Round off** switch in the cart changes it for one bill.
- Auto-switches **Intra-State (`CGST + SGST`)** vs **Inter-State (`IGST`)** from customer state code; resets cleanly back to Intra-State on Walk-in.
- Instant **Tax-Inclusive (MRP)** vs **Tax-Exclusive** billing toggle persisted per held bill.
- Sequential **Invoice (`INV-YYYY-NNNN`)** rollover past `9999`, never longer than the **16 characters** GST allows (a long prefix switches to a 2-digit year), and sequential **Credit Notes (`CN-YYYY-NNNN`)** on returns/refunds.
- Strict validation for GSTIN (including its **check digit**) and state code match, invoice prefix, `NaN`/`Infinity`, negative quantities, and `>100%` discounts.

### Stock-In Bills & Suppliers
- **Stock-In Bills:** Item discounts, several extra expenses (transport, loading, customs), GST (on the total or per product), round off and part payments. A saved bill can be **edited** to add missed items or fix quantities, prices or the supplier; stock moves by the difference, payments stay and the rest becomes balance due. The form shows the **total due to the supplier**. The product list shows each item's **supplier** to Admins.
- **New Product Inside the Bill:** Add a product that is not in your list without leaving the bill.
- **Supplier Accounts:** Opening balance, linked products, all bills, part payments and the balance due for each supplier.
- **Corrections:** Void a wrong stock-in bill, or void one payment, and the stock and balance follow.
- **Price History:** Every change of a selling or cost price, with the old and new amount, the date, who made it and where (product form, CSV import or stock-in bill). Open it for all products from Inventory, or for one with the clock button in its row. Admins only.

### Inventory, Categories & Stock Protection
- Category dropdown with inline **`+ Add New Category...`** creation and full **Settings → Categories** manager (rename propagates to all products; delete blocked while in use).
- Overselling / negative stock blocked by default (configurable via **Allow Negative Stock Sales**).
- **One Product per Name:** `Egg`, `egg` and ` EGG ` count as the same product, in the product form and in CSV import. Removed products free their name but keep their SKU.
- **Remove a Product:** Admins and above can remove a product from the list, with Undo. Old bills, reports and stock history keep it.
- **Partial CSV Import & Export:** Updates existing SKUs while preserving omitted columns (`barcode`, `category`, `hsn_code`, `cost`, `gst`, `stock_qty`), rejects invalid GST values (e.g. `"18%"`) with a detailed error summary modal, and neutralizes spreadsheet formula injection (`=`, `+`, `-`, `@`).
- Full **Stock Movements** audit trail (sales, edits, voids, partial returns, full refunds with credit note reference, manual inward/outward adjustments).

### Shifts, Day-End Close, Reports, Expenses & Updates
- **Cash Drawer Shifts (X-Report):** The counter has one open shift, shared by all accounts, so everyone sees the same balance. Open shifts with a starting float, record **Pay-In** / **Safe Drop** movements, and close shifts with counted cash vs expected cash variance tracking. Cash paid to suppliers and for expenses leaves the expected cash; editing a bill never moves its cash to another shift.
- **Day-End Close (Z-Report):** Preview daily totals and close/lock a business date to prevent new bills, edits, voids, or returns on closed days.
- **Daily Sales & GST Reports:** Gross Sales, GST Collected, Average Bill, Voids, Refunds & Returns (with cash refunded), **Total Expenses**, **Net Cash Flow (Sales − Expenses)**, Payment Split bar (`Cash`, `UPI`, `Card`, `Bank`), GST Slab Summary, HSN Summary, and Top Selling Products. A refund counts on the day it is given, so a month already filed never changes.
- **Shop Expenses Tracker:** Track rent, utilities, salaries, packaging, maintenance, and custom categories with **installment payments**, due tracking, cash vs digital KPIs, and CSV export.
- **Appearance:** Per-user **Theme** (`Light`, `Dark`, `Auto`), **Colour**, **Sidebar** style, **Bill Position** (left / right), **List Rows** spacing and **Animations** (kept on that PC), **Text Size** (`Small`, `Normal`, `Large`, `X-Large` saved in DB), **App Size** (`90%`, `100%`, `110%`, `120%`), collapsible sidebar with floating **profile hover card**, and responsive breakpoints down to `1024×600` / narrow screens.
- **Built-in Bug Report, Feedback & Crash Queue:** Cashiers and Admins submit feedback inside **Settings → Feedback**. Unhandled exceptions prompt the user to send a scrubbed diagnostic report (stripping local usernames and home paths) by email to the developer, with offline queueing and automatic retry. Crashes found at the next start wait until the Super Admin presses **Send**. Setup: [`tools/report-mail`](tools/report-mail/README.md).
- **Automatic Data Upgrade:** Opening a data file from any earlier release (v1.0.0 onwards) moves it to the new structure in memory, checks that no records or money totals changed, and only then saves. The original stays beside it as `*.db.enc.before_upgrade`. Versions 2.0.x cannot open the new data file; to go back, restore a backup made by this version (backups without a password, up to 128 MB, keep the old format) or use the `before_upgrade` file.
- **Auto-Update System:** Checks GitHub Releases for matching edition (`retail`/`demo`) and architecture (`x64`/`x86`), fails closed without a valid `sha256:` digest, streams with a 100 MB cap, verifies exact file size, **SHA-256 digest**, and PE header (`MZ`), drains active HTTP requests before restart, and runs a hardened Windows self-update script with PID wait, `.bak` rollback, and full log tracing.

---

## Role-Based Access Control

| Capability | Cashier | Admin (Store Owner) | Super Admin |
| :--- | :---: | :---: | :---: |
| Billing, Discounts, Held Tabs, Barcode Search, Print Receipts | Yes *(discount limit and GST options set by the owner; price overrides blocked)* | Yes | Yes |
| Cash Drawer Shift *(Open, Pay-In/Drop, Close X-Report)* | Yes | Yes | Yes |
| Customers, Purchase History & **Installment Collection** | Yes *(even bills >1 hr old; dated today only)* | Yes | Yes |
| Edit Own Paid Bills within **1-Hour Window** | Yes | Any bill | Any bill |
| Submit **Refund Requests** *(full or partial)* | Yes *(own / customer-linked bills)* | Direct refund | Direct refund |
| Personal Appearance (Theme, Colour, Sizes & Layout), **Change Own Password** | Yes | Yes | Yes |
| Submit Feedback / Bug Reports (view own) | Yes | Yes | Yes (view & triage all) |
| Inventory CRUD, Stock Adjustments, CSV Import/Export | View only *(costs masked)* | Yes | Yes |
| Stock Movements, Categories, Store & GST Settings | — | Yes | Yes |
| Backdated Bills *(up to 3 months)*, **Void** *(same day)*, **Partial Return**, **Refund** *(payout method)* & **Repurchase** | — | Yes *(password prompt toggleable)* | Yes |
| Approve / Reject **Staff Refund Requests** | — | Yes | Yes |
| Daily GST Reports, **Day-End Close (Z-Report)**, Shift History & Shop Expenses Tracker | — | Yes | Yes |
| Check & Install Software Updates | Notice only | Yes | Yes |
| User Management *(add, edit, delete)* | — | — | Yes |
| Encrypted Backups *(folder picker, schedule, list & password-protected restore)* | — | — | Yes |
| Application, User Activity & Error Report Logs | — | — | Yes |

> **Build-time Super Admin provisioning (Retail builds):** Set `TILVO_SU_ADMIN_USER`, `TILVO_SU_ADMIN_DISPLAY`, and `TILVO_SU_ADMIN_PASSWORD` (or `TILVO_SU_ADMIN_PASSWORD_HASH`) as GitHub Actions secrets during release builds. Secret hashes are tracked in DB settings so in-app password changes persist across restarts. Never pass these secrets into Demo builds.

---

## Security & Encryption

| Layer | Implementation |
| :--- | :--- |
| **Database Encryption** | **AES-256-GCM** encrypted on disk (`retail_pos.db.enc`). SQLite runs in RAM through a small VFS (`ramdb.rs`) — zero plaintext DB files written to disk. Each save adds only the changed blocks to the encrypted file and flushes it before the bill is confirmed (`datafile.rs`); a second copy (`*.db.enc.prev`) gets every save too. A failed save goes back to the last saved state. |
| **Key Protection** | Random 256-bit key wrapped by **Windows DPAPI** (`.dbkey.dpapi`) per Windows user account (`0600` `.dbkey` and temp files on Unix). Refuses to overwrite if key file is missing beside an existing DB. |
| **Password Hashing** | **PBKDF2-HMAC-SHA256** (`300,000` rounds) with per-user salt, volatile memory zeroing, constant-time comparison, dummy-hash login verification against user enumeration, and transparent rehash for legacy accounts. |
| **Sessions & Restore** | 30-day session TTL; optional **auto-lock** after a set time without use (ends the session, keeps the open bill); password change revokes other sessions; repeated wrong passwords must wait, also for refunds and restores. DB restore verifies password outside the DB lock, validates schema version & edition (`retail` vs `demo`), saves a pre-restore safety backup, and invalidates all pre-backup sessions. |
| **Backup Password** | Optional. Each backup carries its own random key, wrapped once by this PC's key and once by the password (PBKDF2), so it opens here without asking and on another PC with the password. Without one, backups open only on the PC and Windows user that made them. |
| **Local HTTP Hardening** | Binds `127.0.0.1:0` only; per-launch `HttpOnly; SameSite=Strict` app cookie; `Host` & `Origin: null` rejection; `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Content-Security-Policy`; concurrency cap (`64`); rate-limited error reporting; verified `/api/health` single-instance handoff. |
| **Safe Logging & Files** | Atomic unique temp writes (`sync_all` + rename), mutex-locked CRLF-sanitized logs (`2 MB` rotation), lock-free panic crash log ingested on next startup, scrubbed issue payloads (usernames/home paths stripped), path-traversal guards on static serving & backups, and CSV formula neutralization. |

---

## Architecture

```mermaid
flowchart LR
    UI["frontend/\nES2019 HTML/CSS/JS\n+ 58mm/80mm/A4 print.js"] <-->|"HTTP /api/* (127.0.0.1:0)\nHttpOnly Cookie + CSP"| SRV["pos_server\n(embedded assets,\nupdater, OS shortcuts)"]
    UI -.->|"Optional Tauri v1.6 IPC"| TAURI["src-tauri/\n(WebView2 109 shell)"]
    SRV --> CORE["pos_core\n(GST paise engine, RBAC,\nreturns, shifts, Z-report)"]
    TAURI --> CORE
    CORE <-->|"in-RAM SQLite, changed blocks saved\nAES-256-GCM + DPAPI"| DB[("retail_pos.db.enc\n+ backups/ & backups/logs/")]
    SRV -.->|"HTTPS + SHA-256 verify"| GH["GitHub Releases\n(Auto-Updater)"]
```

```text
tilvo-smart-bills/
├── crates/
│   ├── pos_core/           # Pure Rust + bundled SQLite (schema v8), GST engine, crypto, RBAC, 97 tests
│   └── pos_server/         # Embedded frontend HTTP server, auto-updater, Win7-11 shortcuts, 12 tests
├── src-tauri/              # Tauri v1.6 desktop shell pinned for Windows 7 SP1 WebView2 109
├── frontend/               # Zero-dependency ES2019 UI + 58mm / 80mm / A4 offline print engine
├── tests/ui/               # 80 browser tests (Playwright) for the whole app
├── docs/
│   ├── screenshots/        # UI screenshots used in this README
│   └── sample_products.csv # Sample CSV template for bulk product import
├── scripts/                # Windows 7 build & portable launcher scripts
└── .github/workflows/      # Native Windows 2022 matrix CI (x64 & x86, PE DLL import audit)
```

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `F2` | Jump to **Billing** and focus barcode / SKU search |
| `Enter` *(in search)* | Add exact barcode/SKU match (or single filtered item) to cart |
| `F4` | **Hold / Park** active cart as a tab *(ignored while a modal is open or editing an invoice)* |
| `F8` | Flush pending cart edits & open **Preview & Pay / Checkout** |
| `Esc` | Close active modal *(locked during active update install)* |

Browser navigation, reload (`F5`, `Ctrl+R`), zoom, print (`Ctrl+P`), and DevTools shortcuts are blocked so the app behaves cleanly like a dedicated POS terminal.

---

## Data, Backup & Log Locations

| Item | Windows (Main Retail) | Windows (Demo) | Linux |
| :--- | :--- | :--- | :--- |
| **Encrypted DB** | `%LOCALAPPDATA%\TilvoSmartBills\retail_pos.db.enc` | `%LOCALAPPDATA%\TilvoSmartBillsDemo\retail_pos.db.enc` | `~/.local/share/TilvoSmartBills[Demo]/retail_pos.db.enc` |
| **DPAPI Key File** | `.dbkey.dpapi` (same folder) | `.dbkey.dpapi` (same folder) | `.dbkey` (`0600`) |
| **Daily Backups** | `backups\` (configurable via folder picker) | `backups\` (configurable) | `backups/` |
| **Exported Activity & App Logs** | `backups\logs\` (`user_activity_logs.csv`, daily CSV, `tilvosmartbills.log`) | `backups\logs\` | `backups/logs/` |
| **App Logs** | `tilvosmartbills.log` (`2 MB` rotated) | `tilvosmartbills.log` | `tilvosmartbills.log` |
| **Update Staging** | `updates\` | `updates\` | `updates/` |

---

## Building & Testing from Source

> **Rust `1.77.2`** (`rust-toolchain.win7.toml`) is the final official Rust release with Tier-1 Windows 7 SP1 support.

```bash
# 1. Run the automated tests
cargo test --workspace                    # pos_core unit + pos_server retail
cargo test -p pos_core --features demo    # business cases and gap checks
cargo test -p pos_server --features demo  # pos_server demo
# Browser tests: see tests/ui/README.md

# 2. Lint & check frontend JS syntax
cargo clippy --workspace --all-targets --all-features -- -D warnings
node --check frontend/app.js && node --check frontend/ui.js && node --check frontend/print.js && node --check frontend/api.js

# 3. Build local standalone binaries (Linux or native Windows)
cargo build --release -p pos_server                  # Main Retail (empty, Setup Wizard)
cargo build --release -p pos_server --features demo  # Demo (pre-loaded sample store)

# 4. Cross-compile / check Windows 7 SP1 targets (from Linux with MinGW-w64)
cargo +1.77.2 check -p pos_server --target x86_64-pc-windows-gnu
cargo +1.77.2 check -p pos_server --target i686-pc-windows-gnu --features demo
```

> **Note:** `pos_server` embeds `frontend/` at compile time via `include_bytes!`. Run `touch crates/pos_server/src/main.rs` before rebuilding if you only edited files inside `frontend/`.

---

## Windows 7 SP1 Compatibility

- Targets **Rust `1.77.2`** with static MSVC CRT linking (`+crt-static`) in `.cargo/config.toml` for both `x86_64-pc-windows-msvc` and `i686-pc-windows-msvc`.
- Pure ES2019 JavaScript and pure ASCII source files (uses `"Rs."` so thermal printers and Win7 legacy fonts never render garbled symbols).
- Opens in Chrome 109 / Edge app mode (`--app=... --start-maximized`) with isolated profile flags suppressing password-save, translate, autofill, and crash-restore popups.
- CI (`build-win7.yml`) automatically builds all 4 executables + 4 zips on every `v*` tag push and verifies every PE binary has zero disallowed DLL imports (`vcruntime`, `msvcp140`, `api-ms-win-crt`, `ucrtbase`) and contains `.rsrc` icon resources.

<details>
<summary><b>Troubleshooting & FAQ</b></summary>

- **Windows SmartScreen warning on first launch:** Click *More info* -> *Run anyway* (unsigned open-source binary).
- **Can I copy just `retail_pos.db.enc` to another PC?** No — Windows DPAPI ties `.dbkey.dpapi` to the Windows user account that created it. Set a **Backup Password** first (setup screen, or **Super Admin → Backup & Restore**), copy a backup file to the new PC, and choose **Restore a backup** on its setup screen. A backup made without a backup password only opens on the PC that made it, unless you have the matching `POS_DB_KEY` (64 hex chars).
- **Where are the update / startup logs?** Sign in as **Super Admin** and open **Settings → Logs**, or read `tilvosmartbills.log` next to the database.
- **Shortcut missing after moving the `.exe`?** Run once from the new location (or pass `--refresh-shortcut`) and both Desktop and Start Menu shortcuts update automatically.
- **Does Demo touch live shop data?** Never — Demo uses a separate `TilvoSmartBillsDemo` folder and rejects cross-edition backup restores.

</details>

---

<div align="center">
<sub>Built with Rust, SQLite, AES-256-GCM, and zero cloud lock-in · <a href="https://github.com/hariprasath-jd/tilvo-smart-bills/releases">All Releases</a> · <a href="https://github.com/hariprasath-jd/tilvo-smart-bills/issues">Report an Issue</a></sub>
</div>
