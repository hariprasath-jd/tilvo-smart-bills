use crate::error::PosResult;
use crate::models::StoreSettings;
#[cfg(any(feature = "demo", test))]
use crate::models::UserRole;
#[cfg(any(feature = "demo", test))]
use crate::security::hash_password;
use chrono::Local;
use rusqlite::{params, Connection};

pub fn init_schema_and_seed(conn: &Connection) -> PosResult<()> {
    init_schema_and_seed_with_mode(conn, cfg!(feature = "demo"))
}

pub fn init_schema_and_seed_with_mode(conn: &Connection, seed_demo: bool) -> PosResult<()> {
    conn.execute_batch(
        "
        PRAGMA journal_mode = WAL;
        PRAGMA foreign_keys = ON;
        PRAGMA busy_timeout = 5000;

        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS users (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            username TEXT NOT NULL UNIQUE COLLATE NOCASE,
            display_name TEXT NOT NULL,
            password_hash TEXT NOT NULL,
            role TEXT NOT NULL CHECK (role IN ('admin', 'cashier')),
            active INTEGER NOT NULL DEFAULT 1,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS sessions (
            token TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS products (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            sku TEXT NOT NULL UNIQUE COLLATE NOCASE,
            barcode TEXT NOT NULL DEFAULT '',
            name TEXT NOT NULL,
            category TEXT NOT NULL DEFAULT 'General',
            hsn_code TEXT NOT NULL DEFAULT '',
            unit TEXT NOT NULL DEFAULT 'pcs',
            price_paise INTEGER NOT NULL,
            cost_paise INTEGER NOT NULL DEFAULT 0,
            gst_rate_bps INTEGER NOT NULL DEFAULT 0,
            stock_qty REAL NOT NULL DEFAULT 0,
            low_stock_threshold REAL NOT NULL DEFAULT 5,
            active INTEGER NOT NULL DEFAULT 1,
            updated_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_products_barcode ON products(barcode);
        CREATE INDEX IF NOT EXISTS idx_products_category ON products(category);

        CREATE TABLE IF NOT EXISTS customers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            phone TEXT NOT NULL DEFAULT '',
            email TEXT NOT NULL DEFAULT '',
            gstin TEXT NOT NULL DEFAULT '',
            state_code TEXT NOT NULL DEFAULT '',
            address TEXT NOT NULL DEFAULT '',
            loyalty_points INTEGER NOT NULL DEFAULT 0,
            total_spent_paise INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS held_bills (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            hold_code TEXT NOT NULL UNIQUE,
            label TEXT NOT NULL DEFAULT '',
            customer_id INTEGER,
            cart_json TEXT NOT NULL,
            discount_type TEXT NOT NULL DEFAULT 'none',
            discount_value REAL NOT NULL DEFAULT 0,
            supply_type TEXT NOT NULL DEFAULT 'intra',
            notes TEXT NOT NULL DEFAULT '',
            cashier_id INTEGER,
            cashier_name TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            FOREIGN KEY (customer_id) REFERENCES customers(id) ON DELETE SET NULL,
            FOREIGN KEY (cashier_id) REFERENCES users(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS sales (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            invoice_no TEXT NOT NULL UNIQUE,
            customer_id INTEGER,
            customer_name TEXT NOT NULL DEFAULT 'Walk-in Customer',
            customer_phone TEXT NOT NULL DEFAULT '',
            customer_gstin TEXT NOT NULL DEFAULT '',
            cashier_id INTEGER,
            cashier_name TEXT NOT NULL DEFAULT '',
            supply_type TEXT NOT NULL DEFAULT 'intra',
            tax_inclusive INTEGER NOT NULL DEFAULT 1,
            subtotal_paise INTEGER NOT NULL,
            discount_paise INTEGER NOT NULL DEFAULT 0,
            taxable_paise INTEGER NOT NULL,
            cgst_paise INTEGER NOT NULL DEFAULT 0,
            sgst_paise INTEGER NOT NULL DEFAULT 0,
            igst_paise INTEGER NOT NULL DEFAULT 0,
            total_tax_paise INTEGER NOT NULL DEFAULT 0,
            round_off_paise INTEGER NOT NULL DEFAULT 0,
            grand_total_paise INTEGER NOT NULL,
            payment_method TEXT NOT NULL,
            cash_paise INTEGER NOT NULL DEFAULT 0,
            upi_paise INTEGER NOT NULL DEFAULT 0,
            card_paise INTEGER NOT NULL DEFAULT 0,
            tendered_paise INTEGER NOT NULL DEFAULT 0,
            change_paise INTEGER NOT NULL DEFAULT 0,
            discount_type TEXT NOT NULL DEFAULT 'none',
            discount_value REAL NOT NULL DEFAULT 0,
            notes TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'completed',
            repurchased_from_id INTEGER,
            created_at TEXT NOT NULL,
            FOREIGN KEY (customer_id) REFERENCES customers(id) ON DELETE SET NULL,
            FOREIGN KEY (cashier_id) REFERENCES users(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_sales_created_at ON sales(created_at);

        CREATE TABLE IF NOT EXISTS sale_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            sale_id INTEGER NOT NULL,
            product_id INTEGER,
            sku TEXT NOT NULL,
            name TEXT NOT NULL,
            hsn_code TEXT NOT NULL DEFAULT '',
            unit TEXT NOT NULL DEFAULT 'pcs',
            qty REAL NOT NULL,
            unit_price_paise INTEGER NOT NULL,
            line_discount_paise INTEGER NOT NULL DEFAULT 0,
            gst_rate_bps INTEGER NOT NULL DEFAULT 0,
            taxable_paise INTEGER NOT NULL,
            cgst_paise INTEGER NOT NULL DEFAULT 0,
            sgst_paise INTEGER NOT NULL DEFAULT 0,
            igst_paise INTEGER NOT NULL DEFAULT 0,
            total_paise INTEGER NOT NULL,
            FOREIGN KEY (sale_id) REFERENCES sales(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE SET NULL
        );

        CREATE TABLE IF NOT EXISTS stock_movements (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            product_id INTEGER NOT NULL,
            delta_qty REAL NOT NULL,
            reason TEXT NOT NULL,
            ref_no TEXT NOT NULL DEFAULT '',
            user_name TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS categories (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL UNIQUE COLLATE NOCASE,
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS expenses (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            expense_date TEXT NOT NULL,
            category TEXT NOT NULL,
            description TEXT NOT NULL,
            amount_paise INTEGER NOT NULL,
            payment_method TEXT NOT NULL DEFAULT 'cash',
            vendor TEXT NOT NULL DEFAULT '',
            notes TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_expenses_date ON expenses(expense_date);
        ",
    )?;

    // Safe migration for older databases created before repurchased_from_id existed
    let has_rep_col: bool = {
        let mut stmt = conn.prepare("PRAGMA table_info(sales)")?;
        let cols = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        cols.iter().any(|c| c == "repurchased_from_id")
    };
    if !has_rep_col {
        conn.execute("ALTER TABLE sales ADD COLUMN repurchased_from_id INTEGER", [])?;
    }
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_sales_repurchased_from ON sales(repurchased_from_id) WHERE repurchased_from_id IS NOT NULL",
        [],
    )?;

    conn.execute("UPDATE settings SET value = 'Rs.' WHERE key = 'currency_symbol' AND value = '\u{20b9}'", [])?;
    let settings_count: i64 =
        conn.query_row("SELECT COUNT(*) FROM settings", [], |r| r.get(0))?;
    if settings_count == 0 {
        #[cfg(any(feature = "demo", test))]
        let defaults = if seed_demo {
            StoreSettings::default_indian_retail()
        } else {
            StoreSettings::default_clean_retail()
        };
        #[cfg(not(any(feature = "demo", test)))]
        let defaults = StoreSettings::default_clean_retail();
        let mut stmt = conn.prepare("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")?;
        for (k, v) in defaults.to_map() {
            stmt.execute(params![k, v])?;
        }
    } else {
        conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES ('show_bill_preview', 'true')", [])?;
        conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES ('require_refund_password', 'true')", [])?;
        conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES ('allow_negative_stock', 'false')", [])?;
    }

    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    if seed_demo {
        #[cfg(any(feature = "demo", test))]
        seed_demo_data(conn, &now)?;
        #[cfg(not(any(feature = "demo", test)))]
        {
            let _ = seed_demo;
        }
    }

    // Ensure categories table always includes every distinct product category + General fallback
    conn.execute(
        "INSERT OR IGNORE INTO categories (name, created_at)
         SELECT DISTINCT TRIM(category), ?1 FROM products WHERE TRIM(category) != ''",
        params![now],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO categories (name, created_at) VALUES ('General', ?1)",
        params![now],
    )?;

    Ok(())
}

#[cfg(any(feature = "demo", test))]
fn seed_demo_data(conn: &Connection, now: &str) -> PosResult<()> {
    let user_count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
    if user_count == 0 {
        conn.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            params![
                "admin",
                "Store Owner (Demo)",
                hash_password("admin123"),
                UserRole::Admin.as_str(),
                now
            ],
        )?;
        conn.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, ?5)",
            params![
                "cashier",
                "Front Counter (Demo)",
                hash_password("cashier123"),
                UserRole::Cashier.as_str(),
                now
            ],
        )?;
    }

    let prod_count: i64 = conn.query_row("SELECT COUNT(*) FROM products", [], |r| r.get(0))?;
    if prod_count == 0 {
        let samples: &[(&str, &str, &str, &str, &str, &str, i64, i64, i32, f64, f64)] = &[
            ("GRC-001", "8901058851234", "India Gate Basmati Rice 5kg", "Staples", "1006", "bag", 54500, 46000, 500, 28.0, 6.0),
            ("GRC-002", "8901725123456", "Aashirvaad Atta 10kg", "Staples", "1101", "bag", 46000, 39500, 0, 22.0, 5.0),
            ("GRC-003", "8901491101837", "Fortune Sunlite Oil 1L", "Staples", "1512", "pkt", 14500, 12200, 500, 42.0, 10.0),
            ("GRC-004", "8906010360012", "Tata Salt 1kg", "Staples", "2501", "pkt", 2800, 2200, 0, 65.0, 15.0),
            ("DRY-001", "8901262010011", "Amul Butter 500g", "Dairy", "0405", "pcs", 28500, 24800, 1200, 18.0, 5.0),
            ("DRY-002", "8901262150120", "Amul Taaza Milk 1L", "Dairy", "0401", "pcs", 7200, 6200, 0, 3.0, 8.0),
            ("BEV-001", "8901030891231", "Tata Tea Gold 500g", "Beverages", "0902", "pkt", 29500, 24500, 500, 24.0, 6.0),
            ("BEV-002", "8901058000908", "Nescafe Classic Jar 100g", "Beverages", "2101", "jar", 39000, 32500, 1800, 16.0, 4.0),
            ("BEV-003", "8901764012301", "Coca-Cola PET 750ml", "Beverages", "2202", "btl", 4500, 3400, 2800, 50.0, 12.0),
            ("SNK-001", "8901491100519", "Britannia Good Day 200g", "Snacks", "1905", "pkt", 4000, 3100, 1800, 60.0, 12.0),
            ("SNK-002", "8901063093412", "Parle-G Gold 1kg", "Snacks", "1905", "pkt", 11000, 8900, 1800, 32.0, 8.0),
            ("SNK-003", "8901491109925", "Haldiram Aloo Bhujia 400g", "Snacks", "2106", "pkt", 11500, 9200, 1200, 4.0, 8.0),
            ("PC-001", "8901030704512", "Dove Cream Bar 125g (Pack of 3)", "Personal Care", "3401", "box", 18900, 15200, 1800, 25.0, 6.0),
            ("PC-002", "8901314010123", "Colgate Strong Teeth 200g", "Personal Care", "3306", "pcs", 12500, 9800, 1800, 36.0, 8.0),
            ("HM-001", "8901030651234", "Surf Excel Matic Liquid 1L", "Household", "3402", "btl", 24000, 19500, 1800, 19.0, 5.0),
            ("HM-002", "8901396381105", "Lizol Disinfectant 975ml", "Household", "3808", "btl", 19900, 16000, 1800, 21.0, 5.0),
            ("EL-001", "8904012340011", "Syska 9W LED Bulb (Cool White)", "Electronics", "8539", "pcs", 12000, 8500, 1800, 2.0, 6.0),
            ("EL-002", "8904012340099", "Duracell AA Battery (Pack of 4)", "Electronics", "8506", "pkt", 16000, 12000, 1800, 30.0, 6.0),
        ];
        let mut stmt = conn.prepare(
            "INSERT INTO products (sku, barcode, name, category, hsn_code, unit, price_paise, cost_paise, gst_rate_bps, stock_qty, low_stock_threshold, active, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 1, ?12)",
        )?;
        for s in samples {
            stmt.execute(params![
                s.0, s.1, s.2, s.3, s.4, s.5, s.6, s.7, s.8, s.9, s.10, now
            ])?;
        }
    }

    let cust_count: i64 = conn.query_row("SELECT COUNT(*) FROM customers", [], |r| r.get(0))?;
    if cust_count == 0 {
        let customers = &[
            ("Rajesh Sharma", "9845011223", "rajesh@example.com", "29AADCS1234K1Z2", "29", "42 CMH Road, Bengaluru", 120, 485000i64),
            ("Priya Nair", "9900122334", "priya.nair@example.com", "", "29", "18 Koramangala 4th Block", 75, 294000i64),
            ("Vikram Enterprise", "9820044556", "accounts@vikrament.in", "27AABCV9876M1Z8", "27", "Andheri East, Mumbai", 340, 1245000i64),
        ];
        let mut stmt = conn.prepare(
            "INSERT INTO customers (name, phone, email, gstin, state_code, address, loyalty_points, total_spent_paise, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        )?;
        for c in customers {
            stmt.execute(params![c.0, c.1, c.2, c.3, c.4, c.5, c.6, c.7, now])?;
        }
    }
    Ok(())
}
