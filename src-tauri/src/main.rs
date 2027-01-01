#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use pos_core::{
    CategoryRecord, CheckoutRequest, CloseDayRequest, CloseShiftRequest,
    CreateRefundRequestPayload, CreateUserRequest, CsvImportResult, Customer, CustomerDetail,
    DashboardSnapshot, DayCloseRecord, DayEndPreview, ExpensePayment, ExpenseRecord, HeldBill,
    HoldBillRequest, InitialSetupRequest, OpenShiftRequest, PartialReturnRequest, PosService, PriceChange,
    PriceChangeFilter,
    Product, QuoteRequest, RecordExpensePaymentRequest, RecordSalePaymentRequest,
    RefundRequestRecord, RepurchaseSaleRequest, ReviewRefundRequestPayload, SalePayment,
    SaleQuote, SaleRecord, SaleReturnRecord, SaleSummary, SalesReport, ShiftCashMovementRequest,
    ShiftRecord, StockAdjustmentRequest, StockMovement, StoreSettings, UpdateSaleRequest,
    UpdateUserRequest, UpsertCategoryRequest, UpsertCustomerRequest, UpsertExpenseRequest,
    UpsertProductRequest, User, UserRole, VoidSaleRequest, CreateStockPurchaseRequest,
    LinkSupplierProductRequest, RecordStockPurchasePaymentRequest, StockPurchasePaymentRecord,
    StockPurchaseRecord, SupplierDetailRecord, SupplierProductRecord, SupplierRecord,
    UpsertSupplierRequest,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Manager, State};

struct AppState {
    svc: Arc<PosService>,
}

fn map_err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

#[tauri::command]
fn api_setup_status(state: State<'_, AppState>) -> Result<Value, String> {
    let needs_setup = state.svc.needs_setup().map_err(map_err)?;
    Ok(json!({ "needs_setup": needs_setup, "demo_mode": state.svc.is_demo() }))
}

#[tauri::command]
fn api_setup(state: State<'_, AppState>, payload: InitialSetupRequest) -> Result<Value, String> {
    let res = state.svc.setup_store(payload).map_err(map_err)?;
    let mut v = serde_json::to_value(res).map_err(map_err)?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert("db_path".to_string(), json!(state.svc.db_path()));
        obj.insert("demo_mode".to_string(), json!(state.svc.is_demo()));
    }
    Ok(v)
}

#[tauri::command]
fn api_login(state: State<'_, AppState>, username: String, password: String) -> Result<Value, String> {
    let res = state.svc.login(&username, &password).map_err(map_err)?;
    let is_su = res.user.role == UserRole::SuperAdmin;
    let mut v = serde_json::to_value(res).map_err(map_err)?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert("demo_mode".to_string(), json!(state.svc.is_demo()));
        if is_su {
            obj.insert("db_path".to_string(), json!(state.svc.db_path()));
        }
    }
    Ok(v)
}

#[tauri::command]
fn api_logout(state: State<'_, AppState>, token: String) -> Result<(), String> {
    state.svc.logout(&token).map_err(map_err)
}

#[tauri::command]
fn api_change_my_password(
    state: State<'_, AppState>,
    token: String,
    current_password: String,
    new_password: String,
) -> Result<(), String> {
    state.svc.change_my_password(&token, &current_password, &new_password).map_err(map_err)
}

#[tauri::command]
fn api_session(state: State<'_, AppState>, token: String) -> Result<Value, String> {
    let (user, settings) = state.svc.get_session(&token).map_err(map_err)?;
    let is_su = user.role == UserRole::SuperAdmin;
    let mut v = json!({ "user": user, "settings": settings, "demo_mode": state.svc.is_demo() });
    if is_su {
        if let Some(obj) = v.as_object_mut() {
            obj.insert("db_path".to_string(), json!(state.svc.db_path()));
        }
    }
    Ok(v)
}

#[tauri::command]
fn api_list_users(state: State<'_, AppState>, token: String) -> Result<Vec<User>, String> {
    state.svc.list_users(&token).map_err(map_err)
}

#[tauri::command]
fn api_create_user(state: State<'_, AppState>, token: String, payload: CreateUserRequest) -> Result<User, String> {
    state.svc.create_user(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_update_user(state: State<'_, AppState>, token: String, payload: UpdateUserRequest) -> Result<User, String> {
    state.svc.update_user(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_delete_user(state: State<'_, AppState>, token: String, id: i64) -> Result<(), String> {
    state.svc.delete_user(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_get_settings(state: State<'_, AppState>, token: String) -> Result<StoreSettings, String> {
    state.svc.get_settings(&token).map_err(map_err)
}

#[tauri::command]
fn api_update_settings(
    state: State<'_, AppState>,
    token: String,
    payload: StoreSettings,
    confirm_password: Option<String>,
) -> Result<StoreSettings, String> {
    state
        .svc
        .update_settings_confirmed(&token, payload, Some(confirm_password.as_deref().unwrap_or("")))
        .map_err(map_err)
}

#[tauri::command]
fn api_dashboard(state: State<'_, AppState>, token: String) -> Result<DashboardSnapshot, String> {
    state.svc.get_dashboard_snapshot(&token).map_err(map_err)
}

#[tauri::command]
fn api_list_products(
    state: State<'_, AppState>,
    token: String,
    search: Option<String>,
    category: Option<String>,
    low_stock: Option<bool>,
    include_inactive: Option<bool>,
) -> Result<Vec<Product>, String> {
    state
        .svc
        .list_products(
            &token,
            search.as_deref(),
            category.as_deref(),
            low_stock.unwrap_or(false),
            include_inactive.unwrap_or(false),
        )
        .map_err(map_err)
}

#[tauri::command]
fn api_list_categories(state: State<'_, AppState>, token: String) -> Result<Vec<String>, String> {
    state.svc.list_categories(&token).map_err(map_err)
}

#[tauri::command]
fn api_upsert_product(state: State<'_, AppState>, token: String, payload: UpsertProductRequest) -> Result<Product, String> {
    state.svc.upsert_product(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_delete_product(state: State<'_, AppState>, token: String, id: i64) -> Result<(), String> {
    state.svc.delete_product(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_adjust_stock(state: State<'_, AppState>, token: String, payload: StockAdjustmentRequest) -> Result<Product, String> {
    state.svc.adjust_stock(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_price_changes(state: State<'_, AppState>, token: String, filter: PriceChangeFilter) -> Result<Vec<PriceChange>, String> {
    state.svc.list_price_changes(&token, filter).map_err(map_err)
}

#[tauri::command]
fn api_list_stock_movements(state: State<'_, AppState>, token: String, limit: Option<i64>) -> Result<Vec<StockMovement>, String> {
    state.svc.list_stock_movements(&token, limit.unwrap_or(100)).map_err(map_err)
}

#[tauri::command]
fn api_export_products_csv(state: State<'_, AppState>, token: String) -> Result<String, String> {
    state.svc.export_products_csv(&token).map_err(map_err)
}

#[tauri::command]
fn api_import_products_csv(state: State<'_, AppState>, token: String, csv_text: String) -> Result<CsvImportResult, String> {
    state.svc.import_products_csv(&token, &csv_text).map_err(map_err)
}

#[tauri::command]
fn api_list_customers(state: State<'_, AppState>, token: String, search: Option<String>) -> Result<Vec<Customer>, String> {
    state.svc.list_customers(&token, search.as_deref()).map_err(map_err)
}

#[tauri::command]
fn api_get_customer_detail(state: State<'_, AppState>, token: String, id: i64) -> Result<CustomerDetail, String> {
    state.svc.get_customer_detail(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_upsert_customer(state: State<'_, AppState>, token: String, payload: UpsertCustomerRequest) -> Result<Customer, String> {
    state.svc.upsert_customer(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_record_customer_payment(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::RecordCustomerPaymentRequest,
) -> Result<Customer, String> {
    state.svc.record_customer_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_void_customer_payment(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::VoidPaymentRequest,
) -> Result<Customer, String> {
    state.svc.void_customer_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_delete_customer(state: State<'_, AppState>, token: String, id: i64) -> Result<(), String> {
    state.svc.delete_customer(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_quote(state: State<'_, AppState>, token: String, payload: QuoteRequest) -> Result<SaleQuote, String> {
    state.svc.quote_sale(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_checkout(state: State<'_, AppState>, token: String, payload: CheckoutRequest) -> Result<SaleRecord, String> {
    state.svc.checkout(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_sales(
    state: State<'_, AppState>,
    token: String,
    search: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<SaleSummary>, String> {
    state
        .svc
        .list_sales(&token, search.as_deref(), from.as_deref(), to.as_deref(), limit.unwrap_or(100))
        .map_err(map_err)
}

#[tauri::command]
fn api_get_sale(state: State<'_, AppState>, token: String, id: i64) -> Result<SaleRecord, String> {
    state.svc.get_sale(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_update_sale(state: State<'_, AppState>, token: String, payload: UpdateSaleRequest) -> Result<SaleRecord, String> {
    state.svc.update_sale(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_refund_sale(
    state: State<'_, AppState>,
    token: String,
    id: i64,
    reason: String,
    password: Option<String>,
    refund_method: Option<String>,
) -> Result<SaleRecord, String> {
    state
        .svc
        .refund_sale_with_method(&token, id, &reason, password.as_deref(), refund_method.as_deref())
        .map_err(map_err)
}

#[tauri::command]
fn api_void_sale(state: State<'_, AppState>, token: String, payload: VoidSaleRequest) -> Result<SaleRecord, String> {
    state.svc.void_sale(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_partial_return_sale(
    state: State<'_, AppState>,
    token: String,
    payload: PartialReturnRequest,
) -> Result<SaleReturnRecord, String> {
    state.svc.partial_return_sale(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_sale_returns(
    state: State<'_, AppState>,
    token: String,
    sale_id: Option<i64>,
) -> Result<Vec<SaleReturnRecord>, String> {
    state.svc.list_sale_returns(&token, sale_id).map_err(map_err)
}

#[tauri::command]
fn api_create_refund_request(
    state: State<'_, AppState>,
    token: String,
    payload: CreateRefundRequestPayload,
) -> Result<RefundRequestRecord, String> {
    state.svc.create_refund_request(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_refund_requests(
    state: State<'_, AppState>,
    token: String,
    status: Option<String>,
) -> Result<Vec<RefundRequestRecord>, String> {
    state.svc.list_refund_requests(&token, status.as_deref()).map_err(map_err)
}

#[tauri::command]
fn api_review_refund_request(
    state: State<'_, AppState>,
    token: String,
    payload: ReviewRefundRequestPayload,
) -> Result<RefundRequestRecord, String> {
    state.svc.review_refund_request(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_record_sale_payment(
    state: State<'_, AppState>,
    token: String,
    payload: RecordSalePaymentRequest,
) -> Result<SaleRecord, String> {
    state.svc.record_sale_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_sale_payments(state: State<'_, AppState>, token: String, sale_id: i64) -> Result<Vec<SalePayment>, String> {
    state.svc.list_sale_payments(&token, sale_id).map_err(map_err)
}

#[tauri::command]
fn api_repurchase_sale(
    state: State<'_, AppState>,
    token: String,
    payload: RepurchaseSaleRequest,
) -> Result<SaleRecord, String> {
    state.svc.repurchase_sale(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_category_records(
    state: State<'_, AppState>,
    token: String,
) -> Result<Vec<CategoryRecord>, String> {
    state.svc.list_category_records(&token).map_err(map_err)
}

#[tauri::command]
fn api_upsert_category(
    state: State<'_, AppState>,
    token: String,
    payload: UpsertCategoryRequest,
) -> Result<CategoryRecord, String> {
    state.svc.upsert_category(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_delete_category(state: State<'_, AppState>, token: String, id: i64) -> Result<(), String> {
    state.svc.delete_category(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_list_expenses(
    state: State<'_, AppState>,
    token: String,
    search: Option<String>,
    category: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<ExpenseRecord>, String> {
    state
        .svc
        .list_expenses(
            &token,
            search.as_deref(),
            category.as_deref(),
            from.as_deref(),
            to.as_deref(),
            limit.unwrap_or(200),
        )
        .map_err(map_err)
}

#[tauri::command]
fn api_upsert_expense(
    state: State<'_, AppState>,
    token: String,
    payload: UpsertExpenseRequest,
) -> Result<ExpenseRecord, String> {
    state.svc.upsert_expense(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_record_expense_payment(
    state: State<'_, AppState>,
    token: String,
    payload: RecordExpensePaymentRequest,
) -> Result<ExpenseRecord, String> {
    state.svc.record_expense_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_expense_payments(
    state: State<'_, AppState>,
    token: String,
    expense_id: i64,
) -> Result<Vec<ExpensePayment>, String> {
    state.svc.list_expense_payments(&token, expense_id).map_err(map_err)
}

#[tauri::command]
fn api_delete_expense(state: State<'_, AppState>, token: String, id: i64) -> Result<(), String> {
    state.svc.delete_expense(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_export_expenses_csv(
    state: State<'_, AppState>,
    token: String,
    from: Option<String>,
    to: Option<String>,
) -> Result<String, String> {
    state
        .svc
        .export_expenses_csv(&token, from.as_deref(), to.as_deref())
        .map_err(map_err)
}

#[tauri::command]
fn api_export_sales_csv(state: State<'_, AppState>, token: String, from: Option<String>, to: Option<String>) -> Result<String, String> {
    state.svc.export_sales_csv(&token, from.as_deref(), to.as_deref()).map_err(map_err)
}

#[tauri::command]
fn api_list_held_bills(state: State<'_, AppState>, token: String) -> Result<Vec<HeldBill>, String> {
    state.svc.list_held_bills(&token).map_err(map_err)
}

#[tauri::command]
fn api_hold_bill(state: State<'_, AppState>, token: String, payload: HoldBillRequest) -> Result<HeldBill, String> {
    state.svc.hold_bill(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_delete_held_bill(state: State<'_, AppState>, token: String, id: i64) -> Result<(), String> {
    state.svc.delete_held_bill(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_sales_report(state: State<'_, AppState>, token: String, from: Option<String>, to: Option<String>) -> Result<SalesReport, String> {
    state.svc.get_sales_report(&token, from.as_deref(), to.as_deref()).map_err(map_err)
}

#[tauri::command]
fn api_get_active_shift(state: State<'_, AppState>, token: String) -> Result<Option<ShiftRecord>, String> {
    state.svc.get_active_shift(&token).map_err(map_err)
}

#[tauri::command]
fn api_open_shift(state: State<'_, AppState>, token: String, payload: OpenShiftRequest) -> Result<ShiftRecord, String> {
    state.svc.open_shift(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_shift_cash_movement(
    state: State<'_, AppState>,
    token: String,
    payload: ShiftCashMovementRequest,
) -> Result<ShiftRecord, String> {
    state.svc.record_shift_cash_movement(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_close_shift(state: State<'_, AppState>, token: String, payload: CloseShiftRequest) -> Result<ShiftRecord, String> {
    state.svc.close_shift(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_shifts(state: State<'_, AppState>, token: String, limit: Option<i64>) -> Result<Vec<ShiftRecord>, String> {
    state.svc.list_shifts(&token, limit.unwrap_or(50)).map_err(map_err)
}

#[tauri::command]
fn api_preview_day_end(
    state: State<'_, AppState>,
    token: String,
    date: Option<String>,
) -> Result<DayEndPreview, String> {
    state.svc.preview_day_end(&token, date.as_deref()).map_err(map_err)
}

#[tauri::command]
fn api_close_day(state: State<'_, AppState>, token: String, payload: CloseDayRequest) -> Result<DayCloseRecord, String> {
    state.svc.close_day(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_day_closes(
    state: State<'_, AppState>,
    token: String,
    limit: Option<i64>,
) -> Result<Vec<DayCloseRecord>, String> {
    state.svc.list_day_closes(&token, limit.unwrap_or(90)).map_err(map_err)
}

#[tauri::command]
fn api_list_suppliers(
    state: State<'_, AppState>,
    token: String,
    search: Option<String>,
) -> Result<Vec<SupplierRecord>, String> {
    state.svc.list_suppliers(&token, search.as_deref()).map_err(map_err)
}

#[tauri::command]
fn api_upsert_supplier(
    state: State<'_, AppState>,
    token: String,
    payload: UpsertSupplierRequest,
) -> Result<SupplierRecord, String> {
    state.svc.upsert_supplier(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_delete_supplier(state: State<'_, AppState>, token: String, id: i64) -> Result<(), String> {
    state.svc.delete_supplier(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_get_supplier_detail(
    state: State<'_, AppState>,
    token: String,
    id: i64,
) -> Result<SupplierDetailRecord, String> {
    state.svc.get_supplier_detail(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_record_supplier_payment(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::RecordSupplierPaymentRequest,
) -> Result<pos_core::models::SupplierPaymentRecord, String> {
    state.svc.record_supplier_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_void_supplier_payment(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::VoidPaymentRequest,
) -> Result<(), String> {
    state.svc.void_supplier_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_link_supplier_product(
    state: State<'_, AppState>,
    token: String,
    payload: LinkSupplierProductRequest,
) -> Result<SupplierProductRecord, String> {
    state.svc.link_supplier_product(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_unlink_supplier_product(
    state: State<'_, AppState>,
    token: String,
    supplier_id: i64,
    product_id: i64,
) -> Result<(), String> {
    state.svc.unlink_supplier_product(&token, supplier_id, product_id).map_err(map_err)
}

#[tauri::command]
fn api_list_product_suppliers(
    state: State<'_, AppState>,
    token: String,
    product_id: i64,
) -> Result<Vec<SupplierProductRecord>, String> {
    state.svc.list_product_suppliers(&token, product_id).map_err(map_err)
}

#[tauri::command]
fn api_void_stock_purchase(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::VoidStockPurchaseRequest,
) -> Result<StockPurchaseRecord, String> {
    state.svc.void_stock_purchase(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_void_stock_purchase_payment(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::VoidPaymentRequest,
) -> Result<StockPurchaseRecord, String> {
    state.svc.void_stock_purchase_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_void_expense_payment(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::VoidPaymentRequest,
) -> Result<ExpenseRecord, String> {
    state.svc.void_expense_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_void_sale_payment(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::VoidPaymentRequest,
) -> Result<SaleRecord, String> {
    state.svc.void_sale_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_stock_purchases(
    state: State<'_, AppState>,
    token: String,
    search: Option<String>,
    from: Option<String>,
    to: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<StockPurchaseRecord>, String> {
    state
        .svc
        .list_stock_purchases(
            &token,
            search.as_deref(),
            from.as_deref(),
            to.as_deref(),
            limit.unwrap_or(200),
        )
        .map_err(map_err)
}

#[tauri::command]
fn api_get_stock_purchase(
    state: State<'_, AppState>,
    token: String,
    id: i64,
) -> Result<StockPurchaseRecord, String> {
    state.svc.get_stock_purchase(&token, id).map_err(map_err)
}

#[tauri::command]
fn api_create_stock_purchase(
    state: State<'_, AppState>,
    token: String,
    payload: CreateStockPurchaseRequest,
) -> Result<StockPurchaseRecord, String> {
    state.svc.create_stock_purchase(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_update_stock_purchase(
    state: State<'_, AppState>,
    token: String,
    payload: pos_core::models::UpdateStockPurchaseRequest,
) -> Result<StockPurchaseRecord, String> {
    state.svc.update_stock_purchase(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_record_stock_purchase_payment(
    state: State<'_, AppState>,
    token: String,
    payload: RecordStockPurchasePaymentRequest,
) -> Result<StockPurchaseRecord, String> {
    state.svc.record_stock_purchase_payment(&token, payload).map_err(map_err)
}

#[tauri::command]
fn api_list_stock_purchase_payments(
    state: State<'_, AppState>,
    token: String,
    purchase_id: i64,
) -> Result<Vec<StockPurchasePaymentRecord>, String> {
    state.svc.list_stock_purchase_payments(&token, purchase_id).map_err(map_err)
}

#[tauri::command]
fn api_backup_db(state: State<'_, AppState>, token: String, dest_dir: String) -> Result<String, String> {
    state.svc.backup_database(&token, &dest_dir).map_err(map_err)
}

fn resolve_db_path(app: &tauri::App) -> PathBuf {
    if let Some(mut dir) = app.path_resolver().app_data_dir() {
        dir.push("retail_pos.db.enc");
        return dir;
    }
    PathBuf::from("data").join("retail_pos.db.enc")
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let db_path = resolve_db_path(app);
            let svc = PosService::open(&db_path).expect("Failed to initialize SQLite POS database");
            app.manage(AppState { svc: Arc::new(svc) });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            api_setup_status,
            api_setup,
            api_login,
            api_logout,
            api_change_my_password,
            api_session,
            api_list_users,
            api_create_user,
            api_update_user,
            api_delete_user,
            api_get_settings,
            api_update_settings,
            api_dashboard,
            api_list_products,
            api_list_categories,
            api_list_category_records,
            api_upsert_category,
            api_delete_category,
            api_upsert_product,
            api_delete_product,
            api_adjust_stock,
            api_list_price_changes,
            api_list_stock_movements,
            api_export_products_csv,
            api_import_products_csv,
            api_list_customers,
            api_get_customer_detail,
            api_upsert_customer,
            api_delete_customer,
            api_record_customer_payment,
            api_void_customer_payment,
            api_quote,
            api_checkout,
            api_list_sales,
            api_get_sale,
            api_update_sale,
            api_refund_sale,
            api_void_sale,
            api_partial_return_sale,
            api_list_sale_returns,
            api_create_refund_request,
            api_list_refund_requests,
            api_review_refund_request,
            api_record_sale_payment,
            api_list_sale_payments,
            api_repurchase_sale,
            api_list_expenses,
            api_upsert_expense,
            api_record_expense_payment,
            api_list_expense_payments,
            api_delete_expense,
            api_export_expenses_csv,
            api_export_sales_csv,
            api_list_held_bills,
            api_hold_bill,
            api_delete_held_bill,
            api_sales_report,
            api_get_active_shift,
            api_open_shift,
            api_shift_cash_movement,
            api_close_shift,
            api_list_shifts,
            api_preview_day_end,
            api_close_day,
            api_list_day_closes,
            api_list_suppliers,
            api_upsert_supplier,
            api_delete_supplier,
            api_get_supplier_detail,
            api_record_supplier_payment,
            api_void_supplier_payment,
            api_link_supplier_product,
            api_unlink_supplier_product,
            api_list_product_suppliers,
            api_void_stock_purchase,
            api_void_stock_purchase_payment,
            api_void_expense_payment,
            api_void_sale_payment,
            api_list_stock_purchases,
            api_get_stock_purchase,
            api_create_stock_purchase,
            api_update_stock_purchase,
            api_record_stock_purchase_payment,
            api_list_stock_purchase_payments,
            api_backup_db
        ])
        .run(tauri::generate_context!())
        .expect("Error while running Tilvo Smart Bills desktop application");
}
