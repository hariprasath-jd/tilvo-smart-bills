# Tilvo Smart Bills - Offline-First Retail POS (Windows 7 SP1 Ready)

An offline-first GST Retail Point of Sale built with **Rust + Tauri v1.6 + SQLite** and engineered specifically to run reliably on **Windows 7 SP1 (32-bit & 64-bit)** as well as Windows 8.1/10/11 and Linux.

## Two Editions (Compiled from One Source Tree)

| Edition | Cargo Feature | Data Directory | Pre-Loaded Data |
| --- | --- | --- | --- |
| **Main Retail** | *(default)* | `%LOCALAPPDATA%\TilvoSmartBills\` | **None** — runs a one-time **Initial Store Setup Wizard** to create the store profile & owner Admin account. Zero demo credentials or sample items compiled in. |
| **Demo** | `--features demo` | `%LOCALAPPDATA%\TilvoSmartBillsDemo\` | Pre-loaded sample store, 18 products, 3 customers, and `DEMO` badge (isolated from live data). |

## Key Features

- **Fast Billing Terminal**
  - USB barcode scanner ready (type/scan + `Enter` auto-adds matching SKU/barcode)
  - Live product search by name, SKU, barcode, or HSN code + category filter chips
  - Same-page **Held Bill Tabs** (`+ New Bill`, auto-parks unsaved active carts when switching)
  - Inline **`+ New` customer** creation directly inside the billing pane
  - Keyboard shortcuts: `F2` search, `F4` hold bill, `F8` checkout/pay, `Esc` close modal
  - Toggleable **bill preview before payment** (`Settings -> Store & GST`)
- **Exact Indian GST Engine (`crates/pos_core/src/gst.rs`)**
  - All monetary math uses **integer paise** (`i64`) — zero floating-point rounding bugs
  - Supports **0%, 5%, 12%, 18%, 28%** GST slabs & HSN codes
  - Auto-switches **Intra-state (CGST + SGST)** vs **Inter-state (IGST)** from customer state code
  - Toggle **Tax-Inclusive (MRP)** vs **Tax-Exclusive** billing on the fly
  - Rejects `NaN`, `Infinity`, negative, and `>100%` discounts; handles invoice rollover past `9999`
- **Thermal & A4 Invoice Printing (`frontend/print.js`)**
  - Built-in print templates for **58mm thermal**, **80mm thermal**, and **A4 GST Tax Invoice** (pure ASCII `"Rs."` for Win7 and thermal printer font compatibility)
  - Zero external fonts or CDNs — prints completely offline
- **Inventory, Categories & Stock Protection**
  - Category dropdown with **`+ Add New Category...`** auto-insert and **Settings -> Categories** manager (rename propagates to products; delete blocked if in use)
  - Automatic stock deduction on checkout, restoration on refund, and **Repurchase** for refunded invoices (creates a new linked invoice; duplicate repurchase blocked)
  - Overselling / negative stock blocked by default (toggleable in Settings)
  - **CSV Export (Admin-only) & Import** (upsert by SKU) + full **Stock Movements** audit trail
- **Role-Based Access Control (RBAC)**
  - **Admin**: Full access to Inventory, Categories, Expenses, Reports, Refunds (with toggleable Admin password prompt), Repurchase, Users, Settings, and Encrypted Backups
  - **Cashier**: Can bill, hold/resume tabs, add customers, and view/edit **only their own bills within 1 hour**. Cannot access Settings, Expenses, DB backup path, stock edits, price overrides, refunds, repurchase, or wholesale cost CSV export
- **Shop Expenses Tracker & Reports**
  - Admin-only `expenses` tracker with date/category filters, CRUD, and CSV export
  - Date-range Daily Sales & GST Report: Gross Sales, GST collected, Average Bill, Refunds, **Total Expenses**, **Net Cash Flow (Sales - Expenses)**, payment split bar, GST Slab Summary, HSN Summary, and Top Selling Products
- **Security & Encryption**
  - **AES-256-GCM** encrypted database (`retail_pos.db.enc`) & backups — zero plaintext SQLite files on disk (runs in RAM via `rusqlite` `serialize`/`deserialize`)
  - Encryption key protected by **Windows DPAPI** (`.dbkey.dpapi`) per Windows user account
  - Password hashing: iterated salted SHA-256 (25,000 rounds)
  - Localhost-only ephemeral port + per-launch `HttpOnly; SameSite=Strict` app cookie (`403 Forbidden` to outside browsers/tools)
  - Silent background GUI subsystem on Windows (no black console window)

## Architecture

```text
win7-retail-pos/
├── crates/
│   ├── pos_core/       # Pure Rust + bundled SQLite + AES-256-GCM engine & business tests
│   └── pos_server/     # Standalone HTTP server with embedded frontend/ (Win7 GUI EXE)
├── src-tauri/          # Tauri v1.6 native desktop shell pinned for Windows 7 SP1
├── frontend/           # Offline-first ES2019 HTML/CSS/JS UI + 58mm/80mm/A4 print engine
├── scripts/            # Windows 7 build & portable launcher scripts
└── .github/workflows/  # CI workflow for building x64 & x86 Windows 7 artifacts
```

## Building & Testing

```bash
# Run all unit & business integration tests (21 tests)
cargo test --workspace

# Build Main Retail server (no pre-loaded data, Setup Wizard on first launch)
cargo build --release -p pos_server

# Build Demo server (pre-loaded sample data, isolated data directory)
cargo build --release -p pos_server --features demo

# Cross-compile Windows 7 SP1 EXEs (requires Rust 1.77.2 + MinGW-w64 win32 toolchain)
cargo +1.77.2 build --release --target x86_64-pc-windows-gnu -p pos_server
cargo +1.77.2 build --release --target i686-pc-windows-gnu -p pos_server
cargo +1.77.2 build --release --target x86_64-pc-windows-gnu -p pos_server --features demo
cargo +1.77.2 build --release --target i686-pc-windows-gnu -p pos_server --features demo
```

## Windows 7 SP1 Notes

- **Rust 1.77.2** is the final official Rust release with Tier-1 Windows 7 SP1 support (`rust-toolchain.win7.toml`).
- **Tauri v1.6** with `transparent: false` is used for WebView2 109 compatibility on Windows 7.
- Standalone `pos_server.exe` builds require zero external DLLs or runtimes and open in Chrome 109 / Edge / default browser app mode.
