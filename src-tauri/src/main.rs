#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use pos_core::{
    CategoryRecord, CheckoutRequest, CreateUserRequest, CsvImportResult, Customer,
    DashboardSnapshot, ExpenseRecord, HeldBill, HoldBillRequest, InitialSetupRequest, PosService,
    Product, QuoteRequest, RepurchaseSaleRequest, SaleQuote, SaleRecord, SaleSummary, SalesReport,
    StockAdjustmentRequest, StockMovement, StoreSettings, UpdateSaleRequest, UpdateUserRequest,
    UpsertCategoryRequest, UpsertCustomerRequest, UpsertExpenseRequest, UpsertProductRequest, User,
    UserRole,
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
    let is_admin = res.user.role == UserRole::Admin;
    let mut v = serde_json::to_value(res).map_err(map_err)?;
    if let Some(obj) = v.as_object_mut() {
        obj.insert("demo_mode".to_string(), json!(state.svc.is_demo()));
        if is_admin {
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
fn api_session(state: State<'_, AppState>, token: String) -> Result<Value, String> {
    let (user, settings) = state.svc.get_session(&token).map_err(map_err)?;
    let is_admin = user.role == UserRole::Admin;
    let mut v = json!({ "user": user, "settings": settings, "demo_mode": state.svc.is_demo() });
    if is_admin {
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
fn api_get_settings(state: State<'_, AppState>, token: String) -> Result<StoreSettings, String> {
    state.svc.get_settings(&token).map_err(map_err)
}

#[tauri::command]
fn api_update_settings(state: State<'_, AppState>, token: String, payload: StoreSettings) -> Result<StoreSettings, String> {
    state.svc.update_settings(&token, payload).map_err(map_err)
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
fn api_upsert_customer(state: State<'_, AppState>, token: String, payload: UpsertCustomerRequest) -> Result<Customer, String> {
    state.svc.upsert_customer(&token, payload).map_err(map_err)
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
) -> Result<SaleRecord, String> {
    state
        .svc
        .refund_sale(&token, id, &reason, password.as_deref())
        .map_err(map_err)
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
            api_session,
            api_list_users,
            api_create_user,
            api_update_user,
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
            api_list_stock_movements,
            api_export_products_csv,
            api_import_products_csv,
            api_list_customers,
            api_upsert_customer,
            api_delete_customer,
            api_quote,
            api_checkout,
            api_list_sales,
            api_get_sale,
            api_update_sale,
            api_refund_sale,
            api_repurchase_sale,
            api_list_expenses,
            api_upsert_expense,
            api_delete_expense,
            api_export_expenses_csv,
            api_export_sales_csv,
            api_list_held_bills,
            api_hold_bill,
            api_delete_held_bill,
            api_sales_report,
            api_backup_db
        ])
        .run(tauri::generate_context!())
        .expect("Error while running Tilvo Smart Bills desktop application");
}
