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
    // Refuse to silently downgrade a database created by a newer app version.
    let has_settings: bool = conn
        .query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'settings'",
            [],
            |r| r.get(0),
        )
        .unwrap_or(false);
    if has_settings {
        if let Ok(ver_str) = conn.query_row::<String, _, _>(
            "SELECT value FROM settings WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        ) {
            if let Ok(ver) = ver_str.trim().parse::<u32>() {
                if ver > CURRENT_SCHEMA_VERSION {
                    return Err(crate::error::PosError::Validation(format!(
                        "Database uses newer schema v{} (this app supports up to v{}). Please upgrade Tilvo Smart Bills.",
                        ver, CURRENT_SCHEMA_VERSION
                    )));
                }
            }
        }
    }

    conn.execute_batch(
        "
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
            role TEXT NOT NULL CHECK (role IN ('superadmin', 'admin', 'cashier')),
            active INTEGER NOT NULL DEFAULT 1,
            font_size TEXT NOT NULL DEFAULT 'normal',
            created_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS sessions (
            token TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL,
            created_at TEXT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS feedback (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            kind TEXT NOT NULL DEFAULT 'bug',
            title TEXT NOT NULL,
            description TEXT NOT NULL,
            page_context TEXT NOT NULL DEFAULT '',
            app_version TEXT NOT NULL DEFAULT '',
            user_id INTEGER,
            username TEXT NOT NULL DEFAULT '',
            user_role TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'open',
            created_at TEXT NOT NULL,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE SET NULL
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

        CREATE TABLE IF NOT EXISTS credit_notes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            credit_note_no TEXT NOT NULL UNIQUE,
            sale_id INTEGER NOT NULL,
            invoice_no TEXT NOT NULL,
            refund_amount_paise INTEGER NOT NULL,
            refund_tax_paise INTEGER NOT NULL DEFAULT 0,
            refund_method TEXT NOT NULL DEFAULT 'cash',
            reason TEXT NOT NULL DEFAULT '',
            refunded_by TEXT NOT NULL DEFAULT '',
            refunded_at TEXT NOT NULL,
            FOREIGN KEY (sale_id) REFERENCES sales(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_credit_notes_date ON credit_notes(refunded_at);
        CREATE INDEX IF NOT EXISTS idx_credit_notes_sale ON credit_notes(sale_id);

        CREATE TABLE IF NOT EXISTS expense_payments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            expense_id INTEGER NOT NULL,
            amount_paise INTEGER NOT NULL,
            payment_method TEXT NOT NULL DEFAULT 'cash',
            paid_at TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            FOREIGN KEY (expense_id) REFERENCES expenses(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_expense_payments_exp ON expense_payments(expense_id);
        CREATE INDEX IF NOT EXISTS idx_expense_payments_date ON expense_payments(paid_at);

        CREATE TABLE IF NOT EXISTS sale_payments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            sale_id INTEGER NOT NULL,
            customer_id INTEGER,
            amount_paise INTEGER NOT NULL,
            payment_method TEXT NOT NULL DEFAULT 'cash',
            paid_at TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            FOREIGN KEY (sale_id) REFERENCES sales(id) ON DELETE CASCADE,
            FOREIGN KEY (customer_id) REFERENCES customers(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_sale_payments_sale ON sale_payments(sale_id);
        CREATE INDEX IF NOT EXISTS idx_sale_payments_cust ON sale_payments(customer_id);
        CREATE INDEX IF NOT EXISTS idx_sale_payments_date ON sale_payments(paid_at);

        CREATE TABLE IF NOT EXISTS activity_logs (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER,
            username TEXT NOT NULL DEFAULT '',
            role TEXT NOT NULL DEFAULT '',
            action TEXT NOT NULL,
            entity_type TEXT NOT NULL DEFAULT '',
            entity_id TEXT NOT NULL DEFAULT '',
            details TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_activity_logs_user_date ON activity_logs(username, created_at);
        CREATE INDEX IF NOT EXISTS idx_activity_logs_date ON activity_logs(created_at);

        CREATE TABLE IF NOT EXISTS error_reports (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT NOT NULL,
            exception_msg TEXT NOT NULL,
            stack_or_context TEXT NOT NULL DEFAULT '',
            source TEXT NOT NULL DEFAULT 'frontend',
            system_info TEXT NOT NULL DEFAULT '',
            log_excerpt TEXT NOT NULL DEFAULT '',
            status TEXT NOT NULL DEFAULT 'pending',
            attempts INTEGER NOT NULL DEFAULT 0,
            last_error TEXT NOT NULL DEFAULT '',
            issue_url TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            sent_at TEXT
        );

        CREATE INDEX IF NOT EXISTS idx_error_reports_status ON error_reports(status);

        CREATE TABLE IF NOT EXISTS shifts (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            user_id INTEGER,
            username TEXT NOT NULL DEFAULT '',
            display_name TEXT NOT NULL DEFAULT '',
            opening_float_paise INTEGER NOT NULL DEFAULT 0 CHECK (opening_float_paise >= 0),
            expected_cash_paise INTEGER NOT NULL DEFAULT 0,
            counted_cash_paise INTEGER,
            variance_paise INTEGER,
            cash_in_paise INTEGER NOT NULL DEFAULT 0,
            cash_out_paise INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'closed')),
            notes TEXT NOT NULL DEFAULT '',
            opened_at TEXT NOT NULL,
            closed_at TEXT,
            closed_by TEXT,
            FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_shifts_status ON shifts(status);
        CREATE INDEX IF NOT EXISTS idx_shifts_user ON shifts(user_id);

        CREATE TABLE IF NOT EXISTS shift_cash_movements (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            shift_id INTEGER NOT NULL,
            kind TEXT NOT NULL CHECK (kind IN ('pay_in', 'drop')),
            amount_paise INTEGER NOT NULL CHECK (amount_paise > 0),
            reason TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            FOREIGN KEY (shift_id) REFERENCES shifts(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_shift_cash_shift ON shift_cash_movements(shift_id);

        CREATE TABLE IF NOT EXISTS day_closes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            business_date TEXT NOT NULL UNIQUE,
            closed_by TEXT NOT NULL DEFAULT '',
            closed_at TEXT NOT NULL,
            bill_count INTEGER NOT NULL DEFAULT 0,
            void_count INTEGER NOT NULL DEFAULT 0,
            refund_count INTEGER NOT NULL DEFAULT 0,
            gross_sales_paise INTEGER NOT NULL DEFAULT 0,
            net_sales_paise INTEGER NOT NULL DEFAULT 0,
            total_tax_paise INTEGER NOT NULL DEFAULT 0,
            total_discounts_paise INTEGER NOT NULL DEFAULT 0,
            cash_collected_paise INTEGER NOT NULL DEFAULT 0,
            upi_collected_paise INTEGER NOT NULL DEFAULT 0,
            card_collected_paise INTEGER NOT NULL DEFAULT 0,
            bank_collected_paise INTEGER NOT NULL DEFAULT 0,
            refunds_paid_paise INTEGER NOT NULL DEFAULT 0,
            expenses_paid_paise INTEGER NOT NULL DEFAULT 0,
            notes TEXT NOT NULL DEFAULT '',
            z_report_json TEXT NOT NULL DEFAULT '{}'
        );


        CREATE TABLE IF NOT EXISTS sale_returns (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            return_no TEXT NOT NULL UNIQUE,
            sale_id INTEGER NOT NULL,
            invoice_no TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'partial' CHECK (kind IN ('partial', 'full')),
            refund_tax_reversal_paise INTEGER NOT NULL CHECK (refund_tax_reversal_paise >= 0),
            refund_tax_paise INTEGER NOT NULL DEFAULT 0,
            cash_refund_paise INTEGER NOT NULL DEFAULT 0 CHECK (cash_refund_paise >= 0),
            refund_method TEXT NOT NULL DEFAULT 'cash',
            reason TEXT NOT NULL DEFAULT '',
            refunded_by TEXT NOT NULL DEFAULT '',
            refunded_at TEXT NOT NULL,
            FOREIGN KEY (sale_id) REFERENCES sales(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_sale_returns_sale ON sale_returns(sale_id);
        CREATE INDEX IF NOT EXISTS idx_sale_returns_date ON sale_returns(refunded_at);

        CREATE TABLE IF NOT EXISTS sale_return_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            return_id INTEGER NOT NULL,
            sale_item_id INTEGER NOT NULL,
            product_id INTEGER,
            sku TEXT NOT NULL,
            name TEXT NOT NULL,
            qty REAL NOT NULL CHECK (qty > 0),
            taxable_paise INTEGER NOT NULL DEFAULT 0,
            cgst_paise INTEGER NOT NULL DEFAULT 0,
            sgst_paise INTEGER NOT NULL DEFAULT 0,
            igst_paise INTEGER NOT NULL DEFAULT 0,
            total_paise INTEGER NOT NULL DEFAULT 0,
            FOREIGN KEY (return_id) REFERENCES sale_returns(id) ON DELETE CASCADE,
            FOREIGN KEY (sale_item_id) REFERENCES sale_items(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_sale_return_items_ret ON sale_return_items(return_id);

        CREATE INDEX IF NOT EXISTS idx_sale_items_sale ON sale_items(sale_id);
        CREATE INDEX IF NOT EXISTS idx_sale_items_product ON sale_items(product_id);
        CREATE INDEX IF NOT EXISTS idx_stock_movements_product ON stock_movements(product_id);
        CREATE INDEX IF NOT EXISTS idx_sales_customer ON sales(customer_id);
        CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);
        CREATE INDEX IF NOT EXISTS idx_held_bills_customer ON held_bills(customer_id);

        CREATE TABLE IF NOT EXISTS suppliers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            name TEXT NOT NULL,
            phone TEXT NOT NULL DEFAULT '',
            gstin TEXT NOT NULL DEFAULT '',
            address TEXT NOT NULL DEFAULT '',
            notes TEXT NOT NULL DEFAULT '',
            opening_balance_paise INTEGER NOT NULL DEFAULT 0 CHECK (opening_balance_paise >= 0),
            opening_balance_date TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_suppliers_name ON suppliers(name);

        CREATE TABLE IF NOT EXISTS supplier_payments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            supplier_id INTEGER NOT NULL,
            amount_paise INTEGER NOT NULL CHECK (amount_paise > 0),
            payment_method TEXT NOT NULL DEFAULT 'cash',
            paid_at TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            is_historical INTEGER NOT NULL DEFAULT 0,
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            voided_at TEXT NOT NULL DEFAULT '',
            void_reason TEXT NOT NULL DEFAULT '',
            voided_by TEXT NOT NULL DEFAULT '',
            FOREIGN KEY (supplier_id) REFERENCES suppliers(id) ON DELETE RESTRICT
        );

        CREATE INDEX IF NOT EXISTS idx_supplier_payments_sup ON supplier_payments(supplier_id);
        CREATE INDEX IF NOT EXISTS idx_supplier_payments_date ON supplier_payments(paid_at);

        CREATE TABLE IF NOT EXISTS stock_purchases (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            bill_no TEXT NOT NULL DEFAULT '',
            purchase_date TEXT NOT NULL,
            due_date TEXT NOT NULL DEFAULT '',
            supplier_id INTEGER,
            supplier_name TEXT NOT NULL,
            supplier_phone TEXT NOT NULL DEFAULT '',
            supplier_gstin TEXT NOT NULL DEFAULT '',
            supplier_address TEXT NOT NULL DEFAULT '',
            total_paise INTEGER NOT NULL CHECK (total_paise > 0),
            paid_amount_paise INTEGER NOT NULL DEFAULT 0 CHECK (paid_amount_paise >= 0),
            balance_due_paise INTEGER NOT NULL DEFAULT 0 CHECK (balance_due_paise >= 0),
            status TEXT NOT NULL DEFAULT 'paid' CHECK (status IN ('paid', 'partial', 'unpaid', 'voided')),
            payment_method TEXT NOT NULL DEFAULT 'cash',
            notes TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            voided_at TEXT NOT NULL DEFAULT '',
            void_reason TEXT NOT NULL DEFAULT '',
            voided_by TEXT NOT NULL DEFAULT '',
            FOREIGN KEY (supplier_id) REFERENCES suppliers(id) ON DELETE RESTRICT
        );

        CREATE INDEX IF NOT EXISTS idx_stock_purchases_date ON stock_purchases(purchase_date);
        CREATE INDEX IF NOT EXISTS idx_stock_purchases_supplier ON stock_purchases(supplier_id);
        CREATE INDEX IF NOT EXISTS idx_stock_purchases_status ON stock_purchases(status);

        CREATE TABLE IF NOT EXISTS stock_purchase_items (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            purchase_id INTEGER NOT NULL,
            product_id INTEGER,
            sku TEXT NOT NULL,
            name TEXT NOT NULL,
            unit TEXT NOT NULL DEFAULT 'pcs',
            qty REAL NOT NULL CHECK (qty > 0),
            unit_cost_paise INTEGER NOT NULL CHECK (unit_cost_paise >= 0),
            line_total_paise INTEGER NOT NULL CHECK (line_total_paise >= 0),
            updated_cost INTEGER NOT NULL DEFAULT 0,
            FOREIGN KEY (purchase_id) REFERENCES stock_purchases(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_stock_purchase_items_p ON stock_purchase_items(purchase_id);

        CREATE TABLE IF NOT EXISTS stock_purchase_payments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            purchase_id INTEGER NOT NULL,
            amount_paise INTEGER NOT NULL CHECK (amount_paise > 0),
            payment_method TEXT NOT NULL DEFAULT 'cash',
            paid_at TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            FOREIGN KEY (purchase_id) REFERENCES stock_purchases(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_stock_purchase_payments_p ON stock_purchase_payments(purchase_id);

        CREATE TABLE IF NOT EXISTS supplier_products (
            supplier_id INTEGER NOT NULL,
            product_id INTEGER NOT NULL,
            last_cost_paise INTEGER NOT NULL DEFAULT 0 CHECK (last_cost_paise >= 0),
            supplier_sku TEXT NOT NULL DEFAULT '',
            updated_at TEXT NOT NULL,
            PRIMARY KEY (supplier_id, product_id),
            FOREIGN KEY (supplier_id) REFERENCES suppliers(id) ON DELETE CASCADE,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_supplier_products_prod ON supplier_products(product_id);

        CREATE TABLE IF NOT EXISTS refund_requests (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            sale_id INTEGER NOT NULL,
            invoice_no TEXT NOT NULL,
            kind TEXT NOT NULL DEFAULT 'full' CHECK (kind IN ('full', 'partial')),
            items_json TEXT NOT NULL DEFAULT '[]',
            refund_method TEXT NOT NULL DEFAULT '',
            reason TEXT NOT NULL DEFAULT '',
            requested_by_id INTEGER,
            requested_by TEXT NOT NULL DEFAULT '',
            requested_at TEXT NOT NULL,
            status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'rejected')),
            reviewed_by TEXT,
            reviewed_at TEXT,
            review_notes TEXT NOT NULL DEFAULT '',
            return_no TEXT,
            FOREIGN KEY (sale_id) REFERENCES sales(id) ON DELETE CASCADE,
            FOREIGN KEY (requested_by_id) REFERENCES users(id) ON DELETE SET NULL
        );

        CREATE INDEX IF NOT EXISTS idx_refund_requests_status ON refund_requests(status, requested_at);
        CREATE INDEX IF NOT EXISTS idx_refund_requests_sale ON refund_requests(sale_id);
        ",
    )?;

    // Safe migrations for older databases (additive only - never clears existing data)
    let table_has_col = |table: &str, col: &str| -> PosResult<bool> {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", table))?;
        let cols = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(cols.iter().any(|c| c == col))
    };

    if !table_has_col("sales", "repurchased_from_id")? {
        conn.execute("ALTER TABLE sales ADD COLUMN repurchased_from_id INTEGER", [])?;
    }
    if !table_has_col("sales", "credit_note_no")? {
        conn.execute("ALTER TABLE sales ADD COLUMN credit_note_no TEXT", [])?;
    }
    if !table_has_col("sales", "refunded_at")? {
        conn.execute("ALTER TABLE sales ADD COLUMN refunded_at TEXT", [])?;
    }
    if !table_has_col("sales", "refunded_by")? {
        conn.execute("ALTER TABLE sales ADD COLUMN refunded_by TEXT", [])?;
    }
    if !table_has_col("sales", "refund_method")? {
        conn.execute("ALTER TABLE sales ADD COLUMN refund_method TEXT", [])?;
    }
    let added_sale_paid = !table_has_col("sales", "paid_amount_paise")?;
    if added_sale_paid {
        conn.execute(
            "ALTER TABLE sales ADD COLUMN paid_amount_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("sales", "balance_due_paise")? {
        conn.execute(
            "ALTER TABLE sales ADD COLUMN balance_due_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("sales", "payment_status")? {
        conn.execute(
            "ALTER TABLE sales ADD COLUMN payment_status TEXT NOT NULL DEFAULT 'paid'",
            [],
        )?;
    }
    if added_sale_paid {
        conn.execute(
            "UPDATE sales SET
                paid_amount_paise = CASE WHEN status = 'refunded' THEN 0 ELSE grand_total_paise END,
                balance_due_paise = 0,
                payment_status = CASE WHEN status = 'refunded' THEN 'refunded' ELSE 'paid' END",
            [],
        )?;
    }
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_sales_repurchased_from ON sales(repurchased_from_id) WHERE repurchased_from_id IS NOT NULL",
        [],
    )?;

    let added_exp_paid = !table_has_col("expenses", "paid_amount_paise")?;
    if added_exp_paid {
        conn.execute(
            "ALTER TABLE expenses ADD COLUMN paid_amount_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("expenses", "balance_due_paise")? {
        conn.execute(
            "ALTER TABLE expenses ADD COLUMN balance_due_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("expenses", "due_date")? {
        conn.execute(
            "ALTER TABLE expenses ADD COLUMN due_date TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    if !table_has_col("expenses", "status")? {
        conn.execute(
            "ALTER TABLE expenses ADD COLUMN status TEXT NOT NULL DEFAULT 'paid'",
            [],
        )?;
    }
    if added_exp_paid {
        conn.execute(
            "UPDATE expenses SET paid_amount_paise = amount_paise, balance_due_paise = 0, status = 'paid'",
            [],
        )?;
    }

    if !table_has_col("sale_items", "raw_line_discount_paise")? {
        conn.execute(
            "ALTER TABLE sale_items ADD COLUMN raw_line_discount_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("sale_items", "bill_discount_share_paise")? {
        conn.execute(
            "ALTER TABLE sale_items ADD COLUMN bill_discount_share_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("held_bills", "tax_inclusive")? {
        conn.execute(
            "ALTER TABLE held_bills ADD COLUMN tax_inclusive INTEGER NOT NULL DEFAULT 1",
            [],
        )?;
    }

    // Schema v4 additive columns (never clears existing data)
    if !table_has_col("sales", "bank_paise")? {
        conn.execute(
            "ALTER TABLE sales ADD COLUMN bank_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    // Tells which shift paid the supplier. Older rows stay blank.
    if !table_has_col("stock_purchase_payments", "created_at")? {
        conn.execute("ALTER TABLE stock_purchase_payments ADD COLUMN created_at TEXT NOT NULL DEFAULT ''", [])?;
    }
    if !table_has_col("sales", "client_request_id")? {
        conn.execute("ALTER TABLE sales ADD COLUMN client_request_id TEXT", [])?;
    }
    conn.execute(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_sales_client_req ON sales(client_request_id) WHERE client_request_id IS NOT NULL",
        [],
    )?;
    if !table_has_col("sales", "voided_at")? {
        conn.execute("ALTER TABLE sales ADD COLUMN voided_at TEXT", [])?;
    }
    if !table_has_col("sales", "voided_by")? {
        conn.execute("ALTER TABLE sales ADD COLUMN voided_by TEXT", [])?;
    }
    if !table_has_col("sales", "void_reason")? {
        conn.execute("ALTER TABLE sales ADD COLUMN void_reason TEXT", [])?;
    }
    if !table_has_col("sales", "refunded_cash_paise")? {
        conn.execute(
            "ALTER TABLE sales ADD COLUMN refunded_cash_paise INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("sale_items", "returned_qty")? {
        conn.execute(
            "ALTER TABLE sale_items ADD COLUMN returned_qty REAL NOT NULL DEFAULT 0",
            [],
        )?;
    }
    if !table_has_col("sale_payments", "kind")? {
        conn.execute(
            "ALTER TABLE sale_payments ADD COLUMN kind TEXT NOT NULL DEFAULT 'payment'",
            [],
        )?;
    }

    // Drop UNIQUE constraint on credit_notes.sale_id so multiple partial/full credit notes can reference one invoice
    let cn_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'credit_notes'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if cn_sql.to_ascii_uppercase().contains("SALE_ID INTEGER NOT NULL UNIQUE") {
        conn.execute_batch(
            "PRAGMA foreign_keys = OFF;
             BEGIN;
             CREATE TABLE credit_notes_new (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 credit_note_no TEXT NOT NULL UNIQUE,
                 sale_id INTEGER NOT NULL,
                 invoice_no TEXT NOT NULL,
                 refund_amount_paise INTEGER NOT NULL,
                 refund_tax_paise INTEGER NOT NULL DEFAULT 0,
                 refund_method TEXT NOT NULL DEFAULT 'cash',
                 reason TEXT NOT NULL DEFAULT '',
                 refunded_by TEXT NOT NULL DEFAULT '',
                 refunded_at TEXT NOT NULL,
                 FOREIGN KEY (sale_id) REFERENCES sales(id) ON DELETE CASCADE
             );
             INSERT INTO credit_notes_new (id, credit_note_no, sale_id, invoice_no, refund_amount_paise, refund_tax_paise, refund_method, reason, refunded_by, refunded_at)
             SELECT id, credit_note_no, sale_id, invoice_no, refund_amount_paise, refund_tax_paise, refund_method, reason, refunded_by, refunded_at FROM credit_notes;
             DROP TABLE credit_notes;
             ALTER TABLE credit_notes_new RENAME TO credit_notes;
             CREATE INDEX IF NOT EXISTS idx_credit_notes_date ON credit_notes(refunded_at);
             CREATE INDEX IF NOT EXISTS idx_credit_notes_sale ON credit_notes(sale_id);
             COMMIT;
             PRAGMA foreign_keys = ON;",
        )?;
    }

    // Safe migration for older databases created before superadmin role or font_size existed
    let users_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'users'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    let has_font_col = table_has_col("users", "font_size")?;
    if !users_sql.contains("superadmin") {
        let font_expr = if has_font_col {
            "COALESCE(font_size, 'normal')"
        } else {
            "'normal'"
        };
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let migrate_sql = format!(
            "BEGIN;
             CREATE TABLE users_new (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 username TEXT NOT NULL UNIQUE COLLATE NOCASE,
                 display_name TEXT NOT NULL,
                 password_hash TEXT NOT NULL,
                 role TEXT NOT NULL CHECK (role IN ('superadmin', 'admin', 'cashier')),
                 active INTEGER NOT NULL DEFAULT 1,
                 font_size TEXT NOT NULL DEFAULT 'normal',
                 created_at TEXT NOT NULL
             );
             INSERT INTO users_new (id, username, display_name, password_hash, role, active, font_size, created_at)
             SELECT id, username, display_name, password_hash, role, active, {}, created_at FROM users;
             DROP TABLE users;
             ALTER TABLE users_new RENAME TO users;
             COMMIT;",
            font_expr
        );
        let res = conn.execute_batch(&migrate_sql);
        if res.is_err() {
            let _ = conn.execute_batch("ROLLBACK;");
        }
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
        res?;
    } else if !has_font_col {
        conn.execute(
            "ALTER TABLE users ADD COLUMN font_size TEXT NOT NULL DEFAULT 'normal'",
            [],
        )?;
    }

    let now = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();

    // Versioned schema migration ledger
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL
        );",
    )?;

    // Schema v7: rebuild stock_purchases if its CHECK constraint lacks 'voided' or lacks RESTRICT FK
    let sp_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'stock_purchases'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();
    if !sp_sql.is_empty() && !sp_sql.contains("'voided'") {
        let has_voided_at = table_has_col("stock_purchases", "voided_at")?;
        let has_void_reason = table_has_col("stock_purchases", "void_reason")?;
        let has_voided_by = table_has_col("stock_purchases", "voided_by")?;
        let va_expr = if has_voided_at { "COALESCE(voided_at, '')" } else { "''" };
        let vr_expr = if has_void_reason { "COALESCE(void_reason, '')" } else { "''" };
        let vb_expr = if has_voided_by { "COALESCE(voided_by, '')" } else { "''" };
        conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        let sp_mig = format!(
            "BEGIN;
             CREATE TABLE stock_purchases_new (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 bill_no TEXT NOT NULL DEFAULT '',
                 purchase_date TEXT NOT NULL,
                 due_date TEXT NOT NULL DEFAULT '',
                 supplier_id INTEGER,
                 supplier_name TEXT NOT NULL,
                 supplier_phone TEXT NOT NULL DEFAULT '',
                 supplier_gstin TEXT NOT NULL DEFAULT '',
                 supplier_address TEXT NOT NULL DEFAULT '',
                 total_paise INTEGER NOT NULL CHECK (total_paise > 0),
                 paid_amount_paise INTEGER NOT NULL DEFAULT 0 CHECK (paid_amount_paise >= 0),
                 balance_due_paise INTEGER NOT NULL DEFAULT 0 CHECK (balance_due_paise >= 0),
                 status TEXT NOT NULL DEFAULT 'paid' CHECK (status IN ('paid', 'partial', 'unpaid', 'voided')),
                 payment_method TEXT NOT NULL DEFAULT 'cash',
                 notes TEXT NOT NULL DEFAULT '',
                 created_by TEXT NOT NULL DEFAULT '',
                 created_at TEXT NOT NULL,
                 voided_at TEXT NOT NULL DEFAULT '',
                 void_reason TEXT NOT NULL DEFAULT '',
                 voided_by TEXT NOT NULL DEFAULT '',
                 FOREIGN KEY (supplier_id) REFERENCES suppliers(id) ON DELETE RESTRICT
             );
             INSERT INTO stock_purchases_new (
                 id, bill_no, purchase_date, due_date, supplier_id, supplier_name,
                 supplier_phone, supplier_gstin, supplier_address, total_paise,
                 paid_amount_paise, balance_due_paise, status, payment_method,
                 notes, created_by, created_at, voided_at, void_reason, voided_by
             )
             SELECT
                 id, bill_no, purchase_date, due_date, supplier_id, supplier_name,
                 supplier_phone, supplier_gstin, supplier_address, total_paise,
                 paid_amount_paise, balance_due_paise, status, payment_method,
                 notes, created_by, created_at, {}, {}, {}
             FROM stock_purchases;
             DROP TABLE stock_purchases;
             ALTER TABLE stock_purchases_new RENAME TO stock_purchases;
             CREATE INDEX IF NOT EXISTS idx_stock_purchases_date ON stock_purchases(purchase_date);
             CREATE INDEX IF NOT EXISTS idx_stock_purchases_supplier ON stock_purchases(supplier_id);
             CREATE INDEX IF NOT EXISTS idx_stock_purchases_status ON stock_purchases(status);
             COMMIT;",
            va_expr, vr_expr, vb_expr
        );
        let res = conn.execute_batch(&sp_mig);
        if res.is_err() {
            let _ = conn.execute_batch("ROLLBACK;");
        }
        let _ = conn.execute_batch("PRAGMA foreign_keys = ON;");
        res?;
    }

    // Schema v7: GST/ITC + batch/expiry on stock_purchase_items
    for (col, ddl) in [
        ("gst_rate_bps", "INTEGER NOT NULL DEFAULT 0"),
        ("taxable_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("cgst_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("sgst_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("igst_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("batch_no", "TEXT NOT NULL DEFAULT ''"),
        ("expiry_date", "TEXT NOT NULL DEFAULT ''"),
    ] {
        if !table_has_col("stock_purchase_items", col)? {
            conn.execute(
                &format!("ALTER TABLE stock_purchase_items ADD COLUMN {} {}", col, ddl),
                [],
            )?;
        }
    }

    // Schema v7: soft-archive active flags
    for tbl in ["suppliers", "customers", "expenses"] {
        if !table_has_col(tbl, "active")? {
            conn.execute(
                &format!("ALTER TABLE {} ADD COLUMN active INTEGER NOT NULL DEFAULT 1", tbl),
                [],
            )?;
        }
    }

    // Schema v7: payment void/reversal columns on all 3 payment tables
    for tbl in ["sale_payments", "expense_payments", "stock_purchase_payments"] {
        for col in ["voided_at", "void_reason", "voided_by"] {
            if !table_has_col(tbl, col)? {
                conn.execute(
                    &format!("ALTER TABLE {} ADD COLUMN {} TEXT NOT NULL DEFAULT ''", tbl, col),
                    [],
                )?;
            }
        }
    }

    // Schema v7: products.category_id FK (backfilled from text category)
    if !table_has_col("products", "category_id")? {
        conn.execute(
            "ALTER TABLE products ADD COLUMN category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL",
            [],
        )?;
    }
    conn.execute(
        "CREATE INDEX IF NOT EXISTS idx_products_category_id ON products(category_id)",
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
    conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES ('backup_auto_enabled', 'true')", [])?;
    conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES ('backup_retention_days', '30')", [])?;
    conn.execute("INSERT OR IGNORE INTO settings (key, value) VALUES ('hold_seq', '0')", [])?;
    // Reports went to GitHub up to 2.0.x. The token for that is of no more use, so it is not kept.
    conn.execute("DELETE FROM settings WHERE key = 'issue_github_token'", [])?;
    conn.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES ('schema_version', ?1)",
        params![CURRENT_SCHEMA_VERSION],
    )?;
    let edition_val = if seed_demo { "demo" } else { "retail" };
    conn.execute(
        "INSERT OR IGNORE INTO settings (key, value) VALUES ('app_edition', ?1)",
        params![edition_val],
    )?;

    // Provision build-time owner superadmin profile when compiled with TILVO_SU_ADMIN_PASSWORD[_HASH]
    ensure_build_su_admin(conn, &now)?;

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
    link_product_categories(conn)?;

    // Schema v7: safely deduplicate any legacy duplicate supplier names before adding UNIQUE index
    let dup_sups: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, name FROM suppliers ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut seen_sup_names = std::collections::HashSet::new();
    for (sid, sname) in dup_sups {
        let key = sname.trim().to_ascii_lowercase();
        if !seen_sup_names.insert(key) {
            let renamed = format!("{} (#{})", sname.trim(), sid);
            conn.execute(
                "UPDATE suppliers SET name = ?1 WHERE id = ?2",
                params![renamed, sid],
            )?;
        }
    }
    // Safely clear duplicate non-empty GSTINs only on newer duplicate rows? No, leave unique check non-destructive by appending nothing if clean:
    let dup_gstins: Vec<(i64, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, UPPER(TRIM(gstin)) FROM suppliers WHERE TRIM(gstin) != '' ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
        rows.collect::<Result<Vec<_>, _>>()?
    };
    let mut seen_gstins = std::collections::HashSet::new();
    let mut has_dup_gstin = false;
    for (_sid, g) in dup_gstins {
        if !seen_gstins.insert(g) {
            has_dup_gstin = true;
            break;
        }
    }
    conn.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS idx_suppliers_name_unique ON suppliers(LOWER(TRIM(name)));
         CREATE UNIQUE INDEX IF NOT EXISTS idx_stock_purchases_sup_bill_unique
             ON stock_purchases(supplier_id, LOWER(TRIM(bill_no)))
             WHERE supplier_id IS NOT NULL AND TRIM(bill_no) != '' AND status != 'voided';
         CREATE INDEX IF NOT EXISTS idx_customers_phone
             ON customers(phone) WHERE TRIM(phone) != '';",
    )?;
    if !has_dup_gstin {
        conn.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_suppliers_gstin_unique
                 ON suppliers(UPPER(TRIM(gstin))) WHERE TRIM(gstin) != '';",
        )?;
    }

    // Schema v8: supplier opening balance + direct/previous supplier payments
    if !table_has_col("suppliers", "opening_balance_paise")? {
        conn.execute(
            "ALTER TABLE suppliers ADD COLUMN opening_balance_paise INTEGER NOT NULL DEFAULT 0 CHECK (opening_balance_paise >= 0)",
            [],
        )?;
    }
    if !table_has_col("suppliers", "opening_balance_date")? {
        conn.execute(
            "ALTER TABLE suppliers ADD COLUMN opening_balance_date TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    if !table_has_col("sales", "no_gst")? {
        conn.execute(
            "ALTER TABLE sales ADD COLUMN no_gst INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    for (tbl, col, ddl) in [
        // Cost at the time of sale. NULL = not known (sold before this column existed).
        ("sale_items", "cost_paise", "INTEGER"),
        ("stock_purchase_items", "discount_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("customers", "opening_balance_paise", "INTEGER NOT NULL DEFAULT 0 CHECK (opening_balance_paise >= 0)"),
        ("customers", "opening_balance_date", "TEXT NOT NULL DEFAULT ''"),
        // NULL follows the store setting.
        ("held_bills", "round_off", "INTEGER"),
        ("stock_purchases", "extra_expense_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("stock_purchases", "extra_expense_note", "TEXT NOT NULL DEFAULT ''"),
        // JSON list when there are several. `extra_expense_paise` always holds their sum.
        ("stock_purchases", "extra_expenses", "TEXT NOT NULL DEFAULT ''"),
        ("stock_purchases", "round_off_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("stock_purchases", "gst_mode", "TEXT NOT NULL DEFAULT ''"),
        ("stock_purchases", "gst_rate_bps", "INTEGER NOT NULL DEFAULT 0"),
        ("stock_purchases", "gst_paise", "INTEGER NOT NULL DEFAULT 0"),
        ("stock_purchase_items", "gst_rate_bps", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        if !table_has_col(tbl, col)? {
            conn.execute(&format!("ALTER TABLE {} ADD COLUMN {} {}", tbl, col, ddl), [])?;
        }
    }
    if !table_has_col("held_bills", "no_gst")? {
        conn.execute(
            "ALTER TABLE held_bills ADD COLUMN no_gst INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS supplier_payments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            supplier_id INTEGER NOT NULL,
            amount_paise INTEGER NOT NULL CHECK (amount_paise > 0),
            payment_method TEXT NOT NULL DEFAULT 'cash',
            paid_at TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            is_historical INTEGER NOT NULL DEFAULT 0,
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            voided_at TEXT NOT NULL DEFAULT '',
            void_reason TEXT NOT NULL DEFAULT '',
            voided_by TEXT NOT NULL DEFAULT '',
            FOREIGN KEY (supplier_id) REFERENCES suppliers(id) ON DELETE RESTRICT
        );
        CREATE INDEX IF NOT EXISTS idx_supplier_payments_sup ON supplier_payments(supplier_id);
        CREATE INDEX IF NOT EXISTS idx_supplier_payments_date ON supplier_payments(paid_at);

        CREATE TABLE IF NOT EXISTS customer_payments (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            customer_id INTEGER NOT NULL,
            amount_paise INTEGER NOT NULL CHECK (amount_paise > 0),
            payment_method TEXT NOT NULL,
            paid_at TEXT NOT NULL,
            notes TEXT NOT NULL DEFAULT '',
            created_by TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            voided_at TEXT NOT NULL DEFAULT '',
            void_reason TEXT NOT NULL DEFAULT '',
            voided_by TEXT NOT NULL DEFAULT '',
            FOREIGN KEY (customer_id) REFERENCES customers(id) ON DELETE RESTRICT
        );
        CREATE INDEX IF NOT EXISTS idx_customer_payments_cust ON customer_payments(customer_id);
        CREATE INDEX IF NOT EXISTS idx_customer_payments_date ON customer_payments(paid_at);",
    )?;

    tidy_indexes_and_rules(conn)?;

    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, name, applied_at)
         VALUES (7, 'v7_itc_batch_uniqueness_soft_archive_payment_voids', ?1)",
        params![now],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, name, applied_at)
         VALUES (?1, 'v8_supplier_opening_balance_and_previous_payments', ?2)",
        params![CURRENT_SCHEMA_VERSION, now],
    )?;
    start_price_history(conn)?;
    // A record only. `schema_version` stays at 8 because v2.0.x can still read this file.
    conn.execute(
        "INSERT OR IGNORE INTO schema_migrations (version, name, applied_at)
         VALUES (9, 'v9_item_cost_index_cleanup_amount_rules', ?1)",
        params![now],
    )?;

    Ok(())
}

/// Points `products.category_id` at the category named in `products.category`. A link is only ever
/// set or corrected, never cleared.
pub(crate) fn link_product_categories(conn: &Connection) -> PosResult<()> {
    const MATCH: &str = "(SELECT c.id FROM categories c
        WHERE LOWER(TRIM(c.name)) = LOWER(TRIM(products.category)) ORDER BY c.id LIMIT 1)";
    conn.execute(
        &format!("UPDATE products SET category_id = {m} WHERE category_id IS NOT COALESCE({m}, category_id)", m = MATCH),
        [],
    )?;
    Ok(())
}

/// Indexes and rules only: no stored row is changed. Safe to repeat, because an older app version
/// recreates the dropped indexes if a shop goes back to it.
fn tidy_indexes_and_rules(conn: &Connection) -> PosResult<()> {
    conn.execute_batch(
        "DROP INDEX IF EXISTS idx_sales_status;
         DROP INDEX IF EXISTS idx_sales_payment_status;
         DROP INDEX IF EXISTS idx_sales_cashier;
         DROP INDEX IF EXISTS idx_stock_movements_date;
         DROP INDEX IF EXISTS idx_day_closes_date;

         -- Nearly every bill is 'completed' and paid, so these stay tiny.
         CREATE INDEX IF NOT EXISTS idx_sales_voided ON sales(created_at) WHERE status = 'voided';
         CREATE INDEX IF NOT EXISTS idx_sales_refunded ON sales(created_at) WHERE status = 'refunded';
         CREATE INDEX IF NOT EXISTS idx_sales_due ON sales(customer_id) WHERE balance_due_paise > 0;
         CREATE INDEX IF NOT EXISTS idx_sale_return_items_item ON sale_return_items(sale_item_id);

         -- Last line of defence for tables made before CHECK rules. Existing rows are not touched.
         CREATE TRIGGER IF NOT EXISTS trg_sales_amounts BEFORE INSERT ON sales
         WHEN NEW.grand_total_paise < 0 OR NEW.paid_amount_paise < 0 OR NEW.balance_due_paise < 0
         BEGIN SELECT RAISE(ABORT, 'Bill amounts cannot be negative'); END;
         CREATE TRIGGER IF NOT EXISTS trg_sale_items_amounts BEFORE INSERT ON sale_items
         WHEN NEW.qty <= 0 OR NEW.unit_price_paise < 0
         BEGIN SELECT RAISE(ABORT, 'Item quantity must be above zero and its price cannot be negative'); END;
         CREATE TRIGGER IF NOT EXISTS trg_sale_payments_amount BEFORE INSERT ON sale_payments
         WHEN NEW.amount_paise <= 0
         BEGIN SELECT RAISE(ABORT, 'Payment amount must be above zero'); END;
         CREATE TRIGGER IF NOT EXISTS trg_products_price_new BEFORE INSERT ON products
         WHEN NEW.price_paise < 0 OR NEW.cost_paise < 0
         BEGIN SELECT RAISE(ABORT, 'Product price and cost cannot be negative'); END;
         CREATE TRIGGER IF NOT EXISTS trg_products_price_edit BEFORE UPDATE OF price_paise, cost_paise ON products
         WHEN NEW.price_paise < 0 OR NEW.cost_paise < 0
         BEGIN SELECT RAISE(ABORT, 'Product price and cost cannot be negative'); END;",
    )?;
    Ok(())
}

/// True if an older app version wrote this database.
pub(crate) fn needs_upgrade(conn: &Connection) -> bool {
    conn.prepare("SELECT cost_paise FROM sale_items LIMIT 0").is_err()
}

/// Creates the price history and, the first time, fills it with the edits v3.0.0 wrote in its activity log.
pub(crate) fn start_price_history(conn: &Connection) -> PosResult<()> {
    let exists: bool = conn.query_row(
        "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = 'product_price_changes'",
        [],
        |r| r.get(0),
    )?;
    if exists {
        return Ok(());
    }
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE product_price_changes (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            product_id INTEGER NOT NULL,
            old_price_paise INTEGER,
            new_price_paise INTEGER NOT NULL,
            old_cost_paise INTEGER,
            new_cost_paise INTEGER NOT NULL,
            source TEXT NOT NULL,
            ref_no TEXT NOT NULL DEFAULT '',
            user_name TEXT NOT NULL DEFAULT '',
            created_at TEXT NOT NULL,
            FOREIGN KEY (product_id) REFERENCES products(id) ON DELETE CASCADE
        );
        CREATE INDEX idx_price_changes_product ON product_price_changes(product_id);",
    )?;
    {
        let mut logs = tx.prepare(
            "SELECT p.id, l.details, COALESCE(u.display_name, l.username), l.created_at
             FROM activity_logs l
             JOIN products p ON p.id = CAST(l.entity_id AS INTEGER)
             LEFT JOIN users u ON u.id = l.user_id
             WHERE l.action = 'PRODUCT_UPDATE' ORDER BY l.id",
        )?;
        let mut rows = logs.query([])?;
        while let Some(r) = rows.next()? {
            let Some([price, new_price, cost, new_cost]) = logged_prices(&r.get::<_, String>(1)?) else { continue };
            if (price, cost) != (new_price, new_cost) {
                tx.execute(
                    "INSERT INTO product_price_changes (product_id, old_price_paise, new_price_paise, old_cost_paise,
                                                        new_cost_paise, source, user_name, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, 'Product Edit', ?6, ?7)",
                    params![r.get::<_, i64>(0)?, price, new_price, cost, new_cost, r.get::<_, String>(2)?, r.get::<_, String>(3)?],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

/// The four amounts of "... price=Rs.1.00 -> Rs.2.00 cost=Rs.3.00 -> Rs.4.00 gst=...", in paise.
fn logged_prices(details: &str) -> Option<[i64; 4]> {
    // From the right, because a product's name can hold anything.
    let (_, prices) = details.rsplit_once(" price=Rs.")?;
    let (price, rest) = prices.split_once(" cost=Rs.")?;
    let (cost, _) = rest.split_once(" gst=")?;
    let paise = |text: &str| {
        let (rupees, paise) = text.split_once('.')?;
        let digits = format!("{}{}", rupees.replace(',', ""), paise);
        digits.parse::<i64>().ok().filter(|n| paise.len() == 2 && *n >= 0)
    };
    let (p0, p1) = price.split_once(" -> Rs.")?;
    let (c0, c1) = cost.split_once(" -> Rs.")?;
    Some([paise(p0)?, paise(p1)?, paise(c0)?, paise(c1)?])
}

/// Rows in each table that holds the shop's records.
pub(crate) fn record_counts(conn: &Connection) -> PosResult<Vec<(&'static str, i64)>> {
    let mut out = Vec::new();
    for tbl in [
        "products", "categories", "customers", "suppliers", "users", "held_bills",
        "sales", "sale_items", "sale_payments", "sale_returns", "sale_return_items", "credit_notes",
        "stock_movements", "stock_purchases", "stock_purchase_items", "stock_purchase_payments",
        "supplier_payments", "customer_payments", "supplier_products", "product_price_changes", "expenses", "expense_payments",
        "shifts", "shift_cash_movements", "day_closes", "refund_requests", "activity_logs",
    ] {
        let exists: bool = conn.query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![tbl],
            |r| r.get(0),
        )?;
        if exists {
            out.push((tbl, conn.query_row(&format!("SELECT COUNT(*) FROM {}", tbl), [], |r| r.get(0))?));
        }
    }
    Ok(out)
}

/// Totals that an upgrade must not change.
pub(crate) fn money_totals(conn: &Connection) -> PosResult<Vec<(&'static str, i64)>> {
    let mut out = Vec::new();
    for (tbl, col) in [
        ("sales", "grand_total_paise"),
        ("sale_items", "total_paise"),
        ("sale_payments", "amount_paise"),
        ("expenses", "amount_paise"),
        ("stock_purchases", "total_paise"),
        ("supplier_payments", "amount_paise"),
        ("customer_payments", "amount_paise"),
        ("customers", "opening_balance_paise"),
    ] {
        // A table that an older version did not have yet counts as empty.
        let total = match conn.prepare(&format!("SELECT COALESCE(SUM({}), 0) FROM {}", col, tbl)) {
            Ok(mut stmt) => stmt.query_row([], |r| r.get(0))?,
            Err(_) => 0,
        };
        out.push((tbl, total));
    }
    Ok(out)
}

/// Gives back space left by deleted rows and dropped indexes, which every save would otherwise write
/// out again. If it fails the database stays as it was.
pub(crate) fn compact_if_wasteful(conn: &Connection) {
    let pages = |name: &str| conn.query_row(&format!("PRAGMA {}", name), [], |r| r.get::<_, i64>(0)).unwrap_or(0);
    if pages("freelist_count") * 10 > pages("page_count") {
        if let Err(e) = conn.execute_batch("VACUUM;") {
            eprintln!("Could not compact the database: {}", e);
        }
    }
}

pub const CURRENT_SCHEMA_VERSION: u32 = 8;

fn ensure_build_su_admin(conn: &Connection, now: &str) -> PosResult<()> {
    let su_hash = option_env!("TILVO_BUILD_SU_HASH");
    let Some(pw_hash) = su_hash.filter(|s| !s.trim().is_empty()) else {
        return Ok(());
    };
    let su_user = option_env!("TILVO_BUILD_SU_USER").unwrap_or("suadmin");
    let su_display = option_env!("TILVO_BUILD_SU_DISPLAY").unwrap_or("Super Admin");
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users WHERE username = ?1",
        params![su_user],
        |r| r.get(0),
    )?;
    let applied_hash: String = conn
        .query_row(
            "SELECT value FROM settings WHERE key = 'build_su_hash_applied'",
            [],
            |r| r.get(0),
        )
        .unwrap_or_default();

    if exists == 0 {
        conn.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, font_size, created_at)
             VALUES (?1, ?2, ?3, 'superadmin', 1, 'normal', ?4)",
            params![su_user, su_display, pw_hash, now],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('build_su_hash_applied', ?1)",
            params![pw_hash],
        )?;
    } else if applied_hash != pw_hash {
        // Only reset password when the build-time secret hash itself changes,
        // preserving intentional in-app password updates across restarts.
        conn.execute(
            "UPDATE users SET role = 'superadmin', active = 1, password_hash = ?1, display_name = ?2 WHERE username = ?3",
            params![pw_hash, su_display, su_user],
        )?;
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES ('build_su_hash_applied', ?1)",
            params![pw_hash],
        )?;
    }
    Ok(())
}

#[cfg(any(feature = "demo", test))]
fn seed_demo_data(conn: &Connection, now: &str) -> PosResult<()> {
    let has_su: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users WHERE role = 'superadmin'",
        [],
        |r| r.get(0),
    )?;
    if has_su == 0 {
        conn.execute(
            "INSERT OR IGNORE INTO users (username, display_name, password_hash, role, active, font_size, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, 'normal', ?5)",
            params![
                "suadmin",
                "Super Admin (Demo)",
                hash_password("suadmin123"),
                UserRole::SuperAdmin.as_str(),
                now
            ],
        )?;
    }
    let user_count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM users WHERE role != 'superadmin'",
        [],
        |r| r.get(0),
    )?;
    if user_count == 0 {
        conn.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, font_size, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, 'normal', ?5)",
            params![
                "admin",
                "Store Owner (Demo)",
                hash_password("admin123"),
                UserRole::Admin.as_str(),
                now
            ],
        )?;
        conn.execute(
            "INSERT INTO users (username, display_name, password_hash, role, active, font_size, created_at)
             VALUES (?1, ?2, ?3, ?4, 1, 'normal', ?5)",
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
        type SampleProduct<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a str, i64, i64, i32, f64, f64);
        let samples: &[SampleProduct<'_>] = &[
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
