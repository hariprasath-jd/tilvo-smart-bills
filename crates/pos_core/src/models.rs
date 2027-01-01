use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    SuperAdmin,
    Admin,
    Cashier,
}

impl UserRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            UserRole::SuperAdmin => "superadmin",
            UserRole::Admin => "admin",
            UserRole::Cashier => "cashier",
        }
    }

    pub fn from_db(s: &str) -> Self {
        if s.eq_ignore_ascii_case("superadmin") {
            UserRole::SuperAdmin
        } else if s.eq_ignore_ascii_case("admin") {
            UserRole::Admin
        } else {
            UserRole::Cashier
        }
    }

    pub fn is_super_admin(&self) -> bool {
        *self == UserRole::SuperAdmin
    }

    pub fn is_admin_or_above(&self) -> bool {
        matches!(self, UserRole::SuperAdmin | UserRole::Admin)
    }
}

pub fn default_font_size() -> String {
    "normal".to_string()
}

pub fn normalize_font_size(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "small" => "small".to_string(),
        "large" => "large".to_string(),
        "xlarge" => "xlarge".to_string(),
        _ => "normal".to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub role: UserRole,
    pub active: bool,
    #[serde(default = "default_font_size")]
    pub font_size: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetFontSizeRequest {
    pub font_size: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResponse {
    pub token: String,
    pub user: User,
    pub settings: StoreSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateUserRequest {
    pub username: String,
    pub display_name: String,
    pub password: String,
    pub role: UserRole,
    #[serde(default)]
    pub font_size: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateUserRequest {
    pub id: i64,
    pub display_name: String,
    pub role: UserRole,
    pub active: bool,
    #[serde(default)]
    pub new_password: Option<String>,
    #[serde(default)]
    pub font_size: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitialSetupRequest {
    pub store_name: String,
    #[serde(default)]
    pub store_phone: String,
    #[serde(default)]
    pub store_address: String,
    #[serde(default)]
    pub gstin: String,
    #[serde(default)]
    pub state_code: String,
    #[serde(default)]
    pub state_name: String,
    #[serde(default = "default_prefix")]
    pub invoice_prefix: String,
    pub admin_username: String,
    pub admin_display_name: String,
    pub admin_password: String,
    /// Lets the shop's backups be opened on another computer.
    #[serde(default)]
    pub backup_password: String,
}

fn default_prefix() -> String {
    "INV".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoreSettings {
    pub store_name: String,
    pub store_address: String,
    pub store_phone: String,
    pub gstin: String,
    pub state_code: String,
    pub state_name: String,
    pub currency_symbol: String,
    pub invoice_prefix: String,
    pub receipt_footer: String,
    pub default_paper_size: String, // "58mm" | "80mm" | "a4"
    pub tax_inclusive: bool,
    pub round_off: bool,
    pub show_bill_preview: bool,
    pub require_refund_password: bool,
    pub allow_negative_stock: bool,
    pub upi_id: String,
    /// Largest share of a bill's list price a cashier may take off. 100 = no limit.
    #[serde(default = "no_discount_limit")]
    pub cashier_max_discount_percent: f64,
    /// Whether a cashier may make a No GST bill or switch prices between with and without GST.
    #[serde(default = "default_true")]
    pub cashier_can_change_gst: bool,
    /// Minutes without use before the screen asks for the password again. 0 = never.
    #[serde(default)]
    pub auto_lock_minutes: i64,
}

fn no_discount_limit() -> f64 {
    100.0
}

impl StoreSettings {
    /// Clean retail defaults with zero fake store identity, GSTIN, address, or UPI.
    pub fn default_clean_retail() -> Self {
        Self {
            store_name: "My Retail Store".to_string(),
            store_address: String::new(),
            store_phone: String::new(),
            gstin: String::new(),
            state_code: String::new(),
            state_name: String::new(),
            currency_symbol: "Rs.".to_string(),
            invoice_prefix: "INV".to_string(),
            receipt_footer: "Thank you for shopping with us!".to_string(),
            default_paper_size: "80mm".to_string(),
            tax_inclusive: true,
            round_off: true,
            show_bill_preview: true,
            require_refund_password: true,
            allow_negative_stock: false,
            upi_id: String::new(),
            cashier_max_discount_percent: 100.0,
            cashier_can_change_gst: true,
            auto_lock_minutes: 0,
        }
    }

    #[cfg(any(feature = "demo", test))]
    pub fn default_indian_retail() -> Self {
        Self {
            store_name: "Shree Mart Retail (Demo)".to_string(),
            store_address: "14 MG Road, Indiranagar, Bengaluru - 560038".to_string(),
            store_phone: "+91 98765 43210".to_string(),
            gstin: "29ABCDE1234F1ZW".to_string(),
            state_code: "29".to_string(),
            state_name: "Karnataka".to_string(),
            currency_symbol: "Rs.".to_string(),
            invoice_prefix: "INV".to_string(),
            receipt_footer: "Thank you for shopping with us! Goods once sold can be exchanged within 7 days with original bill.".to_string(),
            default_paper_size: "80mm".to_string(),
            tax_inclusive: true,
            round_off: true,
            show_bill_preview: true,
            require_refund_password: true,
            allow_negative_stock: false,
            upi_id: "shreemart@upi".to_string(),
            cashier_max_discount_percent: 100.0,
            cashier_can_change_gst: true,
            auto_lock_minutes: 0,
        }
    }

    pub fn to_map(&self) -> HashMap<String, String> {
        let mut m = HashMap::new();
        m.insert("store_name".into(), self.store_name.clone());
        m.insert("store_address".into(), self.store_address.clone());
        m.insert("store_phone".into(), self.store_phone.clone());
        m.insert("gstin".into(), self.gstin.clone());
        m.insert("state_code".into(), self.state_code.clone());
        m.insert("state_name".into(), self.state_name.clone());
        m.insert("currency_symbol".into(), self.currency_symbol.clone());
        m.insert("invoice_prefix".into(), self.invoice_prefix.clone());
        m.insert("receipt_footer".into(), self.receipt_footer.clone());
        m.insert("default_paper_size".into(), self.default_paper_size.clone());
        m.insert(
            "tax_inclusive".into(),
            if self.tax_inclusive { "true" } else { "false" }.into(),
        );
        m.insert(
            "round_off".into(),
            if self.round_off { "true" } else { "false" }.into(),
        );
        m.insert(
            "show_bill_preview".into(),
            if self.show_bill_preview { "true" } else { "false" }.into(),
        );
        m.insert(
            "require_refund_password".into(),
            if self.require_refund_password { "true" } else { "false" }.into(),
        );
        m.insert(
            "allow_negative_stock".into(),
            if self.allow_negative_stock { "true" } else { "false" }.into(),
        );
        m.insert("upi_id".into(), self.upi_id.clone());
        m.insert("cashier_max_discount_percent".into(), self.cashier_max_discount_percent.to_string());
        m.insert("cashier_can_change_gst".into(), self.cashier_can_change_gst.to_string());
        m.insert("auto_lock_minutes".into(), self.auto_lock_minutes.to_string());
        m
    }

    pub fn from_map(m: &HashMap<String, String>) -> Self {
        let d = Self::default_clean_retail();
        let get = |k: &str, fallback: &str| {
            m.get(k)
                .cloned()
                .unwrap_or_else(|| fallback.to_string())
        };
        let get_bool = |k: &str, fallback: bool| match m.get(k).map(|s| s.as_str()) {
            Some("true") | Some("1") => true,
            Some("false") | Some("0") => false,
            _ => fallback,
        };
        Self {
            store_name: get("store_name", &d.store_name),
            store_address: get("store_address", &d.store_address),
            store_phone: get("store_phone", &d.store_phone),
            gstin: get("gstin", &d.gstin),
            state_code: get("state_code", &d.state_code),
            state_name: get("state_name", &d.state_name),
            currency_symbol: get("currency_symbol", &d.currency_symbol),
            invoice_prefix: get("invoice_prefix", &d.invoice_prefix),
            receipt_footer: get("receipt_footer", &d.receipt_footer),
            default_paper_size: get("default_paper_size", &d.default_paper_size),
            tax_inclusive: get_bool("tax_inclusive", d.tax_inclusive),
            round_off: get_bool("round_off", d.round_off),
            show_bill_preview: get_bool("show_bill_preview", d.show_bill_preview),
            require_refund_password: get_bool("require_refund_password", d.require_refund_password),
            allow_negative_stock: get_bool("allow_negative_stock", d.allow_negative_stock),
            upi_id: get("upi_id", &d.upi_id),
            cashier_max_discount_percent: get("cashier_max_discount_percent", "").parse().unwrap_or(100.0),
            cashier_can_change_gst: get_bool("cashier_can_change_gst", d.cashier_can_change_gst),
            auto_lock_minutes: get("auto_lock_minutes", "").parse().unwrap_or(0),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Product {
    pub id: i64,
    pub sku: String,
    pub barcode: String,
    pub name: String,
    pub category: String,
    pub hsn_code: String,
    pub unit: String,
    pub price_paise: i64,
    pub cost_paise: i64,
    /// GST rate in basis points: 0, 500 (5%), 1800 (18%), 4000 (40%), ...
    pub gst_rate_bps: i32,
    pub stock_qty: f64,
    pub low_stock_threshold: f64,
    pub active: bool,
    pub updated_at: String,
    /// Names of linked suppliers, latest purchase first. Filled in product lists for admins.
    #[serde(default)]
    pub suppliers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertProductRequest {
    #[serde(default)]
    pub id: Option<i64>,
    pub sku: String,
    #[serde(default)]
    pub barcode: String,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub hsn_code: String,
    #[serde(default = "default_unit")]
    pub unit: String,
    pub price_paise: i64,
    #[serde(default)]
    pub cost_paise: i64,
    #[serde(default)]
    pub gst_rate_bps: i32,
    #[serde(default)]
    pub stock_qty: f64,
    #[serde(default = "default_threshold")]
    pub low_stock_threshold: f64,
    #[serde(default = "default_true")]
    pub active: bool,
}

fn default_unit() -> String {
    "pcs".to_string()
}

fn default_threshold() -> f64 {
    5.0
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockAdjustmentRequest {
    pub product_id: i64,
    pub delta_qty: f64,
    pub reason: String,
    #[serde(default)]
    pub ref_no: String,
}

/// One change of a product's selling or cost price.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PriceChange {
    pub id: i64,
    pub product_id: i64,
    pub product_name: String,
    pub sku: String,
    /// None when the product was added, so there was no price before.
    pub old_price_paise: Option<i64>,
    pub new_price_paise: i64,
    pub old_cost_paise: Option<i64>,
    pub new_cost_paise: i64,
    /// "Product Added", "Product Edit", "CSV Import", "Stock-In Bill" or "Stock-In Edit".
    pub source: String,
    pub ref_no: String,
    pub user_name: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PriceChangeFilter {
    #[serde(default)]
    pub product_id: Option<i64>,
    /// Part of a product's name, SKU or barcode.
    #[serde(default)]
    pub search: String,
    /// "price" or "cost" for changes of only that one.
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub limit: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockMovement {
    pub id: i64,
    pub product_id: i64,
    pub product_name: String,
    pub sku: String,
    pub delta_qty: f64,
    pub reason: String,
    pub ref_no: String,
    pub user_name: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Customer {
    pub id: i64,
    pub name: String,
    pub phone: String,
    pub email: String,
    pub gstin: String,
    pub state_code: String,
    pub address: String,
    pub loyalty_points: i64,
    pub total_spent_paise: i64,
    #[serde(default)]
    pub unpaid_balance_paise: i64,
    #[serde(default)]
    pub unpaid_bill_count: i64,
    pub created_at: String,
    /// Amount owed from before this app was used.
    #[serde(default)]
    pub opening_balance_paise: i64,
    #[serde(default)]
    pub opening_balance_date: String,
    /// Part of the opening balance not collected yet. Included in `unpaid_balance_paise`.
    #[serde(default)]
    pub opening_due_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertCustomerRequest {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub gstin: String,
    #[serde(default)]
    pub state_code: String,
    #[serde(default)]
    pub address: String,
    /// Admin only. Leave out to keep what is stored.
    #[serde(default)]
    pub opening_balance_paise: Option<i64>,
    #[serde(default)]
    pub opening_balance_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SupplyType {
    /// Intra-state: CGST + SGST (50/50)
    Intra,
    /// Inter-state: IGST (100%)
    Inter,
}

impl SupplyType {
    pub fn as_str(&self) -> &'static str {
        match self {
            SupplyType::Intra => "intra",
            SupplyType::Inter => "inter",
        }
    }

    pub fn from_db(s: &str) -> Self {
        if s.eq_ignore_ascii_case("inter") {
            SupplyType::Inter
        } else {
            SupplyType::Intra
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum DiscountType {
    None,
    Flat,
    Percent,
}

impl DiscountType {
    pub fn as_str(&self) -> &'static str {
        match self {
            DiscountType::None => "none",
            DiscountType::Flat => "flat",
            DiscountType::Percent => "percent",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s.to_ascii_lowercase().as_str() {
            "flat" => DiscountType::Flat,
            "percent" => DiscountType::Percent,
            _ => DiscountType::None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CartLineInput {
    pub product_id: i64,
    pub qty: f64,
    /// Optional line-level unit price override in paise (admin only or default product price)
    #[serde(default)]
    pub unit_price_paise: Option<i64>,
    /// Optional flat line discount in paise
    #[serde(default)]
    pub line_discount_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotedLine {
    pub product_id: i64,
    pub sku: String,
    pub name: String,
    pub hsn_code: String,
    pub unit: String,
    pub qty: f64,
    pub unit_price_paise: i64,
    pub gross_paise: i64,
    pub line_discount_paise: i64,
    pub bill_discount_share_paise: i64,
    pub gst_rate_bps: i32,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HsnSummaryRow {
    pub hsn_code: String,
    pub gst_rate_bps: i32,
    pub total_qty: f64,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_tax_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaleQuote {
    pub supply_type: SupplyType,
    pub tax_inclusive: bool,
    #[serde(default)]
    pub no_gst: bool,
    pub lines: Vec<QuotedLine>,
    pub hsn_summary: Vec<HsnSummaryRow>,
    pub subtotal_paise: i64,
    pub line_discount_total_paise: i64,
    pub bill_discount_paise: i64,
    pub discount_paise: i64,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_tax_paise: i64,
    pub before_round_paise: i64,
    pub round_off_paise: i64,
    pub grand_total_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuoteRequest {
    pub items: Vec<CartLineInput>,
    #[serde(default = "default_supply")]
    pub supply_type: SupplyType,
    #[serde(default = "default_discount")]
    pub discount_type: DiscountType,
    /// Flat discount in paise OR percent in basis points? Keep simple:
    /// For Flat: rupees as f64 (e.g. 50.0 => Rs. 50). For Percent: percentage (e.g. 10.0 => 10%).
    #[serde(default)]
    pub discount_value: f64,
    #[serde(default)]
    pub tax_inclusive: Option<bool>,
    #[serde(default)]
    pub no_gst: bool,
    /// Round this bill to the nearest rupee. None follows the store setting.
    #[serde(default)]
    pub round_off: Option<bool>,
}

fn default_supply() -> SupplyType {
    SupplyType::Intra
}

fn default_discount() -> DiscountType {
    DiscountType::None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutRequest {
    pub items: Vec<CartLineInput>,
    #[serde(default)]
    pub customer_id: Option<i64>,
    #[serde(default = "default_supply")]
    pub supply_type: SupplyType,
    #[serde(default = "default_discount")]
    pub discount_type: DiscountType,
    #[serde(default)]
    pub discount_value: f64,
    #[serde(default)]
    pub tax_inclusive: Option<bool>,
    #[serde(default)]
    pub no_gst: bool,
    /// Round this bill to the nearest rupee. None follows the store setting.
    #[serde(default)]
    pub round_off: Option<bool>,
    /// "cash" | "upi" | "card" | "split"
    pub payment_method: String,
    #[serde(default)]
    pub cash_paise: i64,
    #[serde(default)]
    pub upi_paise: i64,
    #[serde(default)]
    pub card_paise: i64,
    #[serde(default)]
    pub tendered_paise: i64,
    #[serde(default)]
    pub notes: String,
    /// If resuming a held bill, pass its ID so checkout removes it atomically
    #[serde(default)]
    pub held_bill_id: Option<i64>,
    /// Optional backdated invoice date in YYYY-MM-DD (admin only, up to 3 months ago)
    #[serde(default)]
    pub invoice_date: Option<String>,
    /// Optional client-generated idempotency key to prevent duplicate bills on retry
    #[serde(default)]
    pub client_request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaleItemRecord {
    pub id: i64,
    pub product_id: Option<i64>,
    pub sku: String,
    pub name: String,
    pub hsn_code: String,
    pub unit: String,
    pub qty: f64,
    #[serde(default)]
    pub returned_qty: f64,
    pub unit_price_paise: i64,
    pub line_discount_paise: i64,
    #[serde(default)]
    pub raw_line_discount_paise: i64,
    #[serde(default)]
    pub bill_discount_share_paise: i64,
    pub gst_rate_bps: i32,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaleRecord {
    pub id: i64,
    pub invoice_no: String,
    pub customer_id: Option<i64>,
    pub customer_name: String,
    pub customer_phone: String,
    pub customer_gstin: String,
    pub cashier_id: Option<i64>,
    pub cashier_name: String,
    pub supply_type: SupplyType,
    pub tax_inclusive: bool,
    #[serde(default)]
    pub no_gst: bool,
    pub subtotal_paise: i64,
    pub discount_paise: i64,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_tax_paise: i64,
    pub round_off_paise: i64,
    pub grand_total_paise: i64,
    pub payment_method: String,
    pub cash_paise: i64,
    pub upi_paise: i64,
    pub card_paise: i64,
    pub tendered_paise: i64,
    pub change_paise: i64,
    pub discount_type: DiscountType,
    pub discount_value: f64,
    pub notes: String,
    pub status: String,
    #[serde(default)]
    pub credit_note_no: Option<String>,
    #[serde(default)]
    pub refunded_at: Option<String>,
    #[serde(default)]
    pub refunded_by: Option<String>,
    #[serde(default)]
    pub refund_method: Option<String>,
    #[serde(default)]
    pub bank_paise: i64,
    #[serde(default)]
    pub refunded_cash_paise: i64,
    #[serde(default)]
    pub paid_amount_paise: i64,
    #[serde(default)]
    pub balance_due_paise: i64,
    #[serde(default = "default_payment_status")]
    pub payment_status: String,
    #[serde(default)]
    pub voided_at: Option<String>,
    #[serde(default)]
    pub voided_by: Option<String>,
    #[serde(default)]
    pub void_reason: Option<String>,
    #[serde(default)]
    pub is_repurchased: bool,
    #[serde(default)]
    pub repurchased_invoice_no: Option<String>,
    pub created_at: String,
    pub items: Vec<SaleItemRecord>,
    pub hsn_summary: Vec<HsnSummaryRow>,
}

impl SaleRecord {
    /// Whether the bill was rounded off. None when its total was whole rupees anyway, so it cannot be told.
    pub fn was_rounded(&self) -> Option<bool> {
        if self.round_off_paise != 0 {
            Some(true)
        } else if self.grand_total_paise % 100 != 0 {
            Some(false)
        } else {
            None
        }
    }
}

fn default_payment_status() -> String {
    "paid".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaleSummary {
    pub id: i64,
    pub invoice_no: String,
    pub customer_name: String,
    pub cashier_name: String,
    pub item_count: i64,
    pub grand_total_paise: i64,
    pub total_tax_paise: i64,
    pub payment_method: String,
    #[serde(default)]
    pub paid_amount_paise: i64,
    #[serde(default)]
    pub balance_due_paise: i64,
    #[serde(default = "default_payment_status")]
    pub payment_status: String,
    pub status: String,
    pub created_at: String,
    pub editable: bool,
    #[serde(default)]
    pub repurchased_invoice_no: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateSaleRequest {
    pub id: i64,
    pub items: Vec<CartLineInput>,
    #[serde(default)]
    pub customer_id: Option<i64>,
    #[serde(default = "default_supply")]
    pub supply_type: SupplyType,
    #[serde(default = "default_discount")]
    pub discount_type: DiscountType,
    #[serde(default)]
    pub discount_value: f64,
    #[serde(default)]
    pub tax_inclusive: Option<bool>,
    #[serde(default)]
    pub no_gst: bool,
    /// Round this bill to the nearest rupee. None follows the store setting.
    #[serde(default)]
    pub round_off: Option<bool>,
    pub payment_method: String,
    #[serde(default)]
    pub cash_paise: i64,
    #[serde(default)]
    pub upi_paise: i64,
    #[serde(default)]
    pub card_paise: i64,
    #[serde(default)]
    pub tendered_paise: i64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HoldBillRequest {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub customer_id: Option<i64>,
    pub items: Vec<CartLineInput>,
    #[serde(default = "default_discount")]
    pub discount_type: DiscountType,
    #[serde(default)]
    pub discount_value: f64,
    #[serde(default = "default_supply")]
    pub supply_type: SupplyType,
    #[serde(default)]
    pub tax_inclusive: Option<bool>,
    #[serde(default)]
    pub no_gst: bool,
    /// Round this bill to the nearest rupee. None follows the store setting.
    #[serde(default)]
    pub round_off: Option<bool>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HeldBill {
    pub id: i64,
    pub hold_code: String,
    pub label: String,
    pub customer_id: Option<i64>,
    pub customer_name: String,
    pub items: Vec<CartLineInput>,
    pub discount_type: DiscountType,
    pub discount_value: f64,
    pub supply_type: SupplyType,
    #[serde(default = "default_true")]
    pub tax_inclusive: bool,
    #[serde(default)]
    pub no_gst: bool,
    /// Round this bill to the nearest rupee. None follows the store setting.
    #[serde(default)]
    pub round_off: Option<bool>,
    #[serde(default)]
    pub has_unavailable_items: bool,
    pub notes: String,
    pub cashier_name: String,
    pub estimated_total_paise: i64,
    pub item_count: usize,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GstSlabReportRow {
    pub gst_rate_bps: i32,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_tax_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopProductRow {
    pub sku: String,
    pub name: String,
    pub qty_sold: f64,
    pub revenue_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyBreakdownRow {
    pub date: String,
    pub bill_count: i64,
    pub gross_sales_paise: i64,
    pub tax_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalesReport {
    pub from_date: String,
    pub to_date: String,
    pub bill_count: i64,
    pub refund_count: i64,
    pub gross_sales_paise: i64,
    pub discount_paise: i64,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_tax_paise: i64,
    #[serde(default)]
    pub round_off_paise: i64,
    pub cash_paise: i64,
    pub upi_paise: i64,
    pub card_paise: i64,
    #[serde(default)]
    pub bank_paise: i64,
    #[serde(default)]
    pub void_count: i64,
    pub refund_total_paise: i64,
    #[serde(default)]
    pub cash_refunds_paise: i64,
    #[serde(default)]
    pub returns_total_paise: i64,
    pub total_expenses_paise: i64,
    #[serde(default)]
    pub pending_expense_due_paise: i64,
    #[serde(default)]
    pub customer_receivable_paise: i64,
    pub net_cash_flow_paise: i64,
    pub avg_bill_paise: i64,
    pub gst_slabs: Vec<GstSlabReportRow>,
    pub hsn_summary: Vec<HsnSummaryRow>,
    pub top_products: Vec<TopProductRow>,
    pub daily_breakdown: Vec<DailyBreakdownRow>,
    pub low_stock_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CategoryRecord {
    pub id: i64,
    pub name: String,
    pub product_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertCategoryRequest {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepurchaseSaleRequest {
    pub id: i64,
    pub payment_method: String,
    #[serde(default)]
    pub cash_paise: i64,
    #[serde(default)]
    pub upi_paise: i64,
    #[serde(default)]
    pub card_paise: i64,
    #[serde(default)]
    pub tendered_paise: i64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpenseRecord {
    pub id: i64,
    pub expense_date: String,
    pub category: String,
    pub description: String,
    pub amount_paise: i64,
    #[serde(default)]
    pub paid_amount_paise: i64,
    #[serde(default)]
    pub balance_due_paise: i64,
    #[serde(default)]
    pub due_date: String,
    #[serde(default = "default_payment_status")]
    pub status: String,
    pub payment_method: String,
    pub vendor: String,
    pub notes: String,
    pub created_by: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertExpenseRequest {
    #[serde(default)]
    pub id: Option<i64>,
    pub expense_date: String,
    pub category: String,
    pub description: String,
    pub amount_paise: i64,
    /// Optional initial paid amount when creating a bill (defaults to full amount_paise)
    #[serde(default)]
    pub initial_paid_paise: Option<i64>,
    #[serde(default)]
    pub due_date: String,
    pub payment_method: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CsvImportResult {
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardSnapshot {
    pub today_sales_paise: i64,
    pub today_bills: i64,
    pub today_tax_paise: i64,
    pub low_stock_count: i64,
    pub held_bill_count: i64,
    pub product_count: i64,
    pub customer_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    pub repo: String,
    pub auto_check: bool,
    pub has_token: bool,
    pub skipped_version: String,
    pub last_checked: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveUpdateConfigRequest {
    pub repo: String,
    pub auto_check: bool,
    #[serde(default)]
    pub github_token: Option<String>,
    #[serde(default)]
    pub clear_token: bool,
    #[serde(default)]
    pub skipped_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupEntry {
    pub filename: String,
    pub full_path: String,
    pub size_bytes: u64,
    pub modified_at: String,
    pub kind: String, // "daily" | "manual" | "pre-restore" | "backup"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupConfig {
    pub auto_enabled: bool,
    pub backup_dir: String,
    pub effective_dir: String,
    pub retention_days: i64,
    pub last_date: String,
    pub last_status: String,
    /// Whether backups can be opened on another computer.
    #[serde(default)]
    pub has_password: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveBackupConfigRequest {
    pub auto_enabled: bool,
    #[serde(default)]
    pub backup_dir: String,
    #[serde(default = "default_retention_days")]
    pub retention_days: i64,
}

fn default_retention_days() -> i64 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoreBackupRequest {
    pub filename: String,
    pub password: String,
    /// Only for a backup made on another computer.
    #[serde(default)]
    pub backup_password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FeedbackEntry {
    pub id: i64,
    pub kind: String, // "bug" | "feedback" | "feature"
    pub title: String,
    pub description: String,
    pub page_context: String,
    pub app_version: String,
    pub user_id: Option<i64>,
    pub username: String,
    pub user_role: String,
    pub status: String, // "open" | "resolved"
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubmitFeedbackRequest {
    pub kind: String,
    pub title: String,
    pub description: String,
    #[serde(default)]
    pub page_context: String,
    #[serde(default)]
    pub app_version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateFeedbackStatusRequest {
    pub id: i64,
    pub status: String, // "open" | "resolved"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExpensePayment {
    pub id: i64,
    pub expense_id: i64,
    pub amount_paise: i64,
    pub payment_method: String,
    pub paid_at: String,
    pub notes: String,
    pub created_by: String,
    pub created_at: String,
    #[serde(default)]
    pub voided_at: String,
    #[serde(default)]
    pub void_reason: String,
    #[serde(default)]
    pub voided_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordExpensePaymentRequest {
    pub expense_id: i64,
    pub amount_paise: i64,
    pub payment_method: String,
    #[serde(default)]
    pub paid_at: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SalePayment {
    pub id: i64,
    pub sale_id: i64,
    pub invoice_no: String,
    pub customer_id: Option<i64>,
    pub amount_paise: i64,
    pub payment_method: String,
    #[serde(default = "default_sale_payment_kind")]
    pub kind: String,
    pub paid_at: String,
    pub notes: String,
    pub created_by: String,
    pub created_at: String,
    #[serde(default)]
    pub voided_at: String,
    #[serde(default)]
    pub void_reason: String,
    #[serde(default)]
    pub voided_by: String,
}

fn default_sale_payment_kind() -> String {
    "payment".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordSalePaymentRequest {
    pub sale_id: i64,
    pub amount_paise: i64,
    pub payment_method: String,
    #[serde(default)]
    pub paid_at: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomerDetail {
    pub customer: Customer,
    pub total_bills: i64,
    pub total_spent_paise: i64,
    pub total_paid_paise: i64,
    pub total_due_paise: i64,
    pub unpaid_bill_count: i64,
    pub sales: Vec<SaleSummary>,
    pub payments: Vec<SalePayment>,
    /// Payments against the opening balance.
    #[serde(default)]
    pub opening_payments: Vec<CustomerPaymentRecord>,
}

/// A payment a customer made against the opening balance. Bill payments are `SalePayment`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CustomerPaymentRecord {
    pub id: i64,
    pub customer_id: i64,
    pub amount_paise: i64,
    pub payment_method: String,
    pub paid_at: String,
    pub notes: String,
    pub created_by: String,
    pub created_at: String,
    pub voided_at: String,
    pub void_reason: String,
    pub voided_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordCustomerPaymentRequest {
    pub customer_id: i64,
    pub amount_paise: i64,
    #[serde(default)]
    pub payment_method: String,
    #[serde(default)]
    pub paid_at: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivityLogEntry {
    pub id: i64,
    pub user_id: Option<i64>,
    pub username: String,
    pub role: String,
    pub action: String,
    pub entity_type: String,
    pub entity_id: String,
    pub details: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorReportEntry {
    pub id: i64,
    pub title: String,
    pub exception_msg: String,
    pub stack_or_context: String,
    pub source: String,
    pub system_info: String,
    pub log_excerpt: String,
    pub status: String, // "pending" | "sent" | "manual" | "failed"
    pub attempts: i64,
    pub last_error: String,
    pub issue_url: String,
    pub created_by: String,
    pub created_at: String,
    pub sent_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateErrorReportRequest {
    pub title: String,
    pub exception_msg: String,
    #[serde(default)]
    pub stack_or_context: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub system_info: String,
    #[serde(default)]
    pub log_excerpt: String,
    #[serde(default)]
    pub submit_now: bool,
}

// -----------------------------------------------------------------------------
// Schema v4: Void, Partial Returns, Shifts, and Day-End Close
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoidSaleRequest {
    pub id: i64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartialReturnLineInput {
    pub sale_item_id: i64,
    pub qty: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartialReturnRequest {
    pub sale_id: i64,
    pub items: Vec<PartialReturnLineInput>,
    #[serde(default)]
    pub refund_method: Option<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub password: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaleReturnItemRecord {
    pub id: i64,
    pub sale_item_id: i64,
    pub product_id: Option<i64>,
    pub sku: String,
    pub name: String,
    pub qty: f64,
    pub taxable_paise: i64,
    pub cgst_paise: i64,
    pub sgst_paise: i64,
    pub igst_paise: i64,
    pub total_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaleReturnRecord {
    pub id: i64,
    pub return_no: String,
    pub sale_id: i64,
    pub invoice_no: String,
    pub kind: String, // "partial" | "full"
    pub refund_tax_reversal_paise: i64,
    pub refund_tax_paise: i64,
    pub cash_refund_paise: i64,
    pub refund_method: String,
    pub reason: String,
    pub refunded_by: String,
    pub refunded_at: String,
    pub items: Vec<SaleReturnItemRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftCashMovement {
    pub id: i64,
    pub shift_id: i64,
    pub kind: String, // "pay_in" | "drop"
    pub amount_paise: i64,
    pub reason: String,
    pub created_by: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftRecord {
    pub id: i64,
    pub user_id: Option<i64>,
    pub username: String,
    pub display_name: String,
    pub opening_float_paise: i64,
    pub cash_sales_paise: i64,
    pub cash_refunds_paise: i64,
    pub cash_in_paise: i64,
    pub cash_out_paise: i64,
    pub expected_cash_paise: i64,
    pub counted_cash_paise: Option<i64>,
    pub variance_paise: Option<i64>,
    pub status: String, // "open" | "closed"
    pub notes: String,
    pub opened_at: String,
    pub closed_at: Option<String>,
    pub closed_by: Option<String>,
    #[serde(default)]
    pub movements: Vec<ShiftCashMovement>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenShiftRequest {
    pub opening_float_paise: i64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShiftCashMovementRequest {
    pub kind: String, // "pay_in" | "drop"
    pub amount_paise: i64,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseShiftRequest {
    pub counted_cash_paise: i64,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DayCloseRecord {
    pub id: i64,
    pub business_date: String,
    pub closed_by: String,
    pub closed_at: String,
    pub bill_count: i64,
    pub void_count: i64,
    pub refund_count: i64,
    pub gross_sales_paise: i64,
    pub net_sales_paise: i64,
    pub total_tax_paise: i64,
    pub total_discounts_paise: i64,
    pub cash_collected_paise: i64,
    pub upi_collected_paise: i64,
    pub card_collected_paise: i64,
    pub bank_collected_paise: i64,
    pub refunds_paid_paise: i64,
    pub expenses_paid_paise: i64,
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseDayRequest {
    #[serde(default)]
    pub business_date: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DayEndPreview {
    pub business_date: String,
    pub is_closed: bool,
    pub closed_record: Option<DayCloseRecord>,
    pub open_shift_count: i64,
    pub bill_count: i64,
    pub void_count: i64,
    pub refund_count: i64,
    pub gross_sales_paise: i64,
    pub net_sales_paise: i64,
    pub total_tax_paise: i64,
    pub total_discounts_paise: i64,
    pub cash_collected_paise: i64,
    pub upi_collected_paise: i64,
    pub card_collected_paise: i64,
    pub bank_collected_paise: i64,
    pub refunds_paid_paise: i64,
    pub expenses_paid_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefundRequestRecord {
    pub id: i64,
    pub sale_id: i64,
    pub invoice_no: String,
    pub kind: String, // "full" | "partial"
    pub items: Vec<PartialReturnLineInput>,
    pub refund_method: String,
    pub reason: String,
    pub requested_by_id: Option<i64>,
    pub requested_by: String,
    pub requested_at: String,
    pub status: String, // "pending" | "approved" | "rejected"
    pub reviewed_by: Option<String>,
    pub reviewed_at: Option<String>,
    pub review_notes: String,
    pub return_no: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRefundRequestPayload {
    pub sale_id: i64,
    #[serde(default)]
    pub kind: String, // "full" | "partial"
    #[serde(default)]
    pub items: Vec<PartialReturnLineInput>,
    #[serde(default)]
    pub refund_method: Option<String>,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReviewRefundRequestPayload {
    pub id: i64,
    pub approve: bool,
    #[serde(default)]
    pub refund_method: Option<String>,
    #[serde(default)]
    pub review_notes: String,
    #[serde(default)]
    pub password: Option<String>,
}

// -----------------------------------------------------------------------------
// Schema v5: Suppliers & Bulk Stock-In Purchase Bills
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplierRecord {
    pub id: i64,
    pub name: String,
    pub phone: String,
    pub gstin: String,
    pub address: String,
    pub notes: String,
    #[serde(default)]
    pub opening_balance_paise: i64,
    #[serde(default)]
    pub opening_balance_date: String,
    #[serde(default)]
    pub opening_paid_paise: i64,
    #[serde(default)]
    pub opening_due_paise: i64,
    pub total_billed_paise: i64,
    pub total_due_paise: i64,
    pub bill_count: i64,
    #[serde(default)]
    pub product_count: i64,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpsertSupplierRequest {
    #[serde(default)]
    pub id: Option<i64>,
    pub name: String,
    #[serde(default)]
    pub phone: String,
    #[serde(default)]
    pub gstin: String,
    #[serde(default)]
    pub address: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub opening_balance_paise: Option<i64>,
    #[serde(default)]
    pub opening_balance_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockPurchaseItemInput {
    pub product_id: i64,
    pub qty: f64,
    pub unit_cost_paise: i64,
    /// Supplier discount on the whole line (not per unit).
    #[serde(default)]
    pub discount_paise: i64,
    #[serde(default)]
    pub update_product_cost: bool,
    /// Used when the bill's `gst_mode` is "product".
    #[serde(default)]
    pub gst_rate_bps: i32,
}

/// Transport, loading, customs or similar on a supplier's bill.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtraExpense {
    #[serde(default)]
    pub note: String,
    pub amount_paise: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateStockPurchaseRequest {
    #[serde(default)]
    pub bill_no: String,
    #[serde(default)]
    pub purchase_date: String,
    #[serde(default)]
    pub due_date: String,
    #[serde(default)]
    pub supplier_id: Option<i64>,
    #[serde(default)]
    pub supplier_name: String,
    #[serde(default)]
    pub supplier_phone: String,
    #[serde(default)]
    pub supplier_gstin: String,
    #[serde(default)]
    pub supplier_address: String,
    #[serde(default)]
    pub save_supplier: bool,
    pub items: Vec<StockPurchaseItemInput>,
    #[serde(default)]
    pub extra_expenses: Vec<ExtraExpense>,
    /// How GST is added: "" not at all, "total" on all items together, "product" at each item's own rate.
    #[serde(default)]
    pub gst_mode: String,
    /// For "total": the rate, or 0 when `gst_paise` was typed from the supplier's bill.
    #[serde(default)]
    pub gst_rate_bps: i32,
    #[serde(default)]
    pub gst_paise: i64,
    /// Added to the total to match the supplier's rounded bill. Below zero rounds down.
    #[serde(default)]
    pub round_off_paise: i64,
    /// One extra expense, from before there could be several. Not used when `extra_expenses` has any.
    #[serde(default)]
    pub extra_expense_paise: i64,
    #[serde(default)]
    pub extra_expense_note: String,
    #[serde(default)]
    pub initial_paid_paise: Option<i64>,
    #[serde(default)]
    pub payment_method: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateStockPurchaseRequest {
    pub purchase_id: i64,
    /// The bill as it should be. `initial_paid_paise` is not used: payments stay as they are.
    #[serde(flatten)]
    pub bill: CreateStockPurchaseRequest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockPurchaseItemRecord {
    pub id: i64,
    pub purchase_id: i64,
    pub product_id: Option<i64>,
    pub sku: String,
    pub name: String,
    pub unit: String,
    pub qty: f64,
    pub unit_cost_paise: i64,
    #[serde(default)]
    pub discount_paise: i64,
    /// Amount payable for the line, after its discount and before GST.
    pub line_total_paise: i64,
    /// Used when the bill's `gst_mode` is "product".
    #[serde(default)]
    pub gst_rate_bps: i32,
    pub updated_cost: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockPurchasePaymentRecord {
    pub id: i64,
    pub purchase_id: i64,
    #[serde(default)]
    pub bill_no: String,
    pub amount_paise: i64,
    pub payment_method: String,
    pub paid_at: String,
    pub notes: String,
    pub created_by: String,
    #[serde(default)]
    pub voided_at: String,
    #[serde(default)]
    pub void_reason: String,
    #[serde(default)]
    pub voided_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordStockPurchasePaymentRequest {
    pub purchase_id: i64,
    pub amount_paise: i64,
    #[serde(default)]
    pub payment_method: String,
    #[serde(default)]
    pub paid_at: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoidStockPurchaseRequest {
    pub purchase_id: i64,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoidPaymentRequest {
    pub payment_id: i64,
    #[serde(default)]
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StockPurchaseRecord {
    pub id: i64,
    pub bill_no: String,
    pub purchase_date: String,
    pub due_date: String,
    pub supplier_id: Option<i64>,
    pub supplier_name: String,
    pub supplier_phone: String,
    pub supplier_gstin: String,
    pub supplier_address: String,
    /// Item totals after discount, plus GST, the extra expenses and the round off.
    pub total_paise: i64,
    #[serde(default)]
    pub gst_mode: String,
    #[serde(default)]
    pub gst_rate_bps: i32,
    #[serde(default)]
    pub gst_paise: i64,
    #[serde(default)]
    pub round_off_paise: i64,
    /// Sum of the extra expenses, and their names joined by commas.
    #[serde(default)]
    pub extra_expense_paise: i64,
    #[serde(default)]
    pub extra_expense_note: String,
    /// Empty in lists of bills; filled when one bill is opened.
    #[serde(default)]
    pub extra_expenses: Vec<ExtraExpense>,
    pub paid_amount_paise: i64,
    pub balance_due_paise: i64,
    pub status: String,
    pub payment_method: String,
    pub item_count: i64,
    pub notes: String,
    pub created_by: String,
    pub created_at: String,
    #[serde(default)]
    pub voided_at: String,
    #[serde(default)]
    pub void_reason: String,
    #[serde(default)]
    pub voided_by: String,
    #[serde(default)]
    pub items: Vec<StockPurchaseItemRecord>,
    #[serde(default)]
    pub payments: Vec<StockPurchasePaymentRecord>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplierProductRecord {
    pub supplier_id: i64,
    pub supplier_name: String,
    pub product_id: i64,
    pub sku: String,
    pub name: String,
    pub category: String,
    pub unit: String,
    pub current_stock_qty: f64,
    pub last_cost_paise: i64,
    pub supplier_sku: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LinkSupplierProductRequest {
    pub supplier_id: i64,
    pub product_id: i64,
    #[serde(default)]
    pub last_cost_paise: i64,
    #[serde(default)]
    pub supplier_sku: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplierPaymentRecord {
    pub id: i64,
    pub supplier_id: i64,
    pub amount_paise: i64,
    pub payment_method: String,
    pub paid_at: String,
    pub notes: String,
    #[serde(default)]
    pub is_historical: bool,
    pub created_by: String,
    pub created_at: String,
    #[serde(default)]
    pub voided_at: String,
    #[serde(default)]
    pub void_reason: String,
    #[serde(default)]
    pub voided_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecordSupplierPaymentRequest {
    pub supplier_id: i64,
    pub amount_paise: i64,
    #[serde(default)]
    pub payment_method: String,
    #[serde(default)]
    pub paid_at: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub is_historical: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SupplierDetailRecord {
    pub supplier: SupplierRecord,
    pub products: Vec<SupplierProductRecord>,
    pub purchases: Vec<StockPurchaseRecord>,
    pub payments: Vec<StockPurchasePaymentRecord>,
    #[serde(default)]
    pub direct_payments: Vec<SupplierPaymentRecord>,
}


