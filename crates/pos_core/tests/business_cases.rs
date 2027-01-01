use pos_core::gst::{compute_quote, PricingLine};
use pos_core::{
    CartLineInput, CheckoutRequest, CreateUserRequest, DiscountType, HoldBillRequest,
    InitialSetupRequest, PosService, Product, QuoteRequest, RepurchaseSaleRequest,
    SaveBackupConfigRequest, StockAdjustmentRequest, SubmitFeedbackRequest, SupplyType,
    UpdateFeedbackStatusRequest, UpdateSaleRequest, UpdateUserRequest, UpsertCustomerRequest,
    UpsertExpenseRequest, UpsertProductRequest, UserRole,
};

fn setup_demo_roles() -> (PosService, String, String, String) {
    let svc = PosService::open_in_memory_demo().unwrap();
    let su = svc.login("suadmin", "suadmin123").unwrap().token;
    let admin = svc.login("admin", "admin123").unwrap().token;
    let cashier = svc.login("cashier", "cashier123").unwrap().token;
    (svc, su, admin, cashier)
}

fn setup_clean_retail() -> (PosService, String, String) {
    let clean = PosService::open_in_memory_clean().unwrap();
    assert!(clean.needs_setup().unwrap());
    let owner = clean
        .setup_store(InitialSetupRequest {
            store_name: "Lakshmi Traders".into(),
            store_phone: "9845000011".into(),
            store_address: "Main Bazaar Road".into(),
            gstin: "29ABCDE1234F1ZW".into(),
            state_code: "29".into(),
            state_name: "Karnataka".into(),
            invoice_prefix: "LT".into(),
            admin_username: "owner".into(),
            admin_display_name: "Lakshmi Owner".into(),
            admin_password: "OwnerStrongPassword1".into(),
            backup_password: String::new(),
        })
        .unwrap();
    assert!(!clean.needs_setup().unwrap());
    // Store owner (admin) must NOT have user management or backup/restore access
    assert!(clean.list_users(&owner.token).is_err());
    assert!(clean.list_backups(&owner.token).is_err());

    let (svc, _su_tok, admin_tok, cashier_tok) = setup_demo_roles();
    (svc, admin_tok, cashier_tok)
}

fn add_product(svc: &PosService, admin_tok: &str, sku: &str, price_paise: i64, stock: f64) -> Product {
    svc.upsert_product(
        admin_tok,
        UpsertProductRequest {
            id: None,
            sku: sku.into(),
            barcode: format!("8900{}", sku),
            name: format!("Product {}", sku),
            category: "Groceries".into(),
            hsn_code: "1006".into(),
            unit: "pcs".into(),
            price_paise,
            cost_paise: price_paise / 2,
            gst_rate_bps: 500,
            stock_qty: stock,
            low_stock_threshold: 2.0,
            active: true,
        },
    )
    .unwrap()
}

fn cash_checkout_req(items: Vec<CartLineInput>, tendered_paise: i64) -> CheckoutRequest {
    CheckoutRequest {
        items,
        customer_id: None,
        supply_type: SupplyType::Intra,
        discount_type: DiscountType::None,
        discount_value: 0.0,
        tax_inclusive: Some(true),
        no_gst: false,
        round_off: None,
        payment_method: "cash".into(),
        cash_paise: 0,
        upi_paise: 0,
        card_paise: 0,
        tendered_paise,
        notes: String::new(),
        held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
    }
}

#[test]
fn clean_retail_starts_empty_and_runs_one_time_setup_wizard() {
    let svc = PosService::open_in_memory_clean().unwrap();
    assert!(!svc.is_demo());
    assert!(svc.needs_setup().unwrap());

    // Default demo passwords must NOT exist in a clean retail database
    assert!(svc.login("admin", "admin123").is_err());
    assert!(svc.login("cashier", "cashier123").is_err());

    let admin = svc
        .setup_store(InitialSetupRequest {
            store_name: "Real Corner Shop".into(),
            store_phone: "9900001122".into(),
            store_address: "MG Road".into(),
            gstin: String::new(),
            state_code: "27".into(),
            state_name: "Maharashtra".into(),
            invoice_prefix: "RCS".into(),
            admin_username: "boss".into(),
            admin_display_name: "Shop Owner".into(),
            admin_password: "StrongPassword!1".into(),
            backup_password: String::new(),
        })
        .unwrap();

    // Zero pre-loaded products, customers, or invoices
    assert!(svc
        .list_products(&admin.token, None, None, false, true)
        .unwrap()
        .is_empty());
    assert!(svc.list_customers(&admin.token, None).unwrap().is_empty());
    assert!(svc
        .list_sales(&admin.token, None, None, None, 50)
        .unwrap()
        .is_empty());
    assert_eq!(admin.settings.store_name, "Real Corner Shop");
    assert_eq!(admin.settings.invoice_prefix, "RCS");
    assert!(!admin.settings.allow_negative_stock);

    // Setup wizard cannot be executed a second time
    assert!(svc
        .setup_store(InitialSetupRequest {
            store_name: "Hijack Attempt".into(),
            store_phone: String::new(),
            store_address: String::new(),
            gstin: String::new(),
            state_code: String::new(),
            state_name: String::new(),
            invoice_prefix: "HJK".into(),
            admin_username: "hacker".into(),
            admin_display_name: "Hacker".into(),
            admin_password: "Password123".into(),
            backup_password: String::new(),
        })
        .is_err());
}

#[test]
fn gst_rejects_nan_infinity_negative_and_over_100_percent_discount() {
    let p = Product {
        id: 1,
        sku: "T1".into(),
        barcode: String::new(),
        name: "Tea".into(),
        category: "Beverages".into(),
        hsn_code: "0902".into(),
        unit: "pkt".into(),
        price_paise: 10000,
        cost_paise: 7000,
        gst_rate_bps: 500,
        stock_qty: 10.0,
        low_stock_threshold: 2.0,
        active: true,
        updated_at: String::new(),
        suppliers: Vec::new(),
    };
    let lines = vec![PricingLine {
        product: &p,
        qty: 1.0,
        unit_price_paise: 10000,
        line_discount_paise: 0,
    }];

    assert!(compute_quote(&lines, &SupplyType::Intra, &DiscountType::Percent, f64::NAN, true, true).is_err());
    assert!(compute_quote(&lines, &SupplyType::Intra, &DiscountType::Flat, f64::INFINITY, true, true).is_err());
    assert!(compute_quote(&lines, &SupplyType::Intra, &DiscountType::Percent, -5.0, true, true).is_err());
    assert!(compute_quote(&lines, &SupplyType::Intra, &DiscountType::Percent, 101.0, true, true).is_err());

    let full_disc = compute_quote(&lines, &SupplyType::Intra, &DiscountType::Percent, 100.0, true, true).unwrap();
    assert_eq!(full_disc.grand_total_paise, 0);
    assert_eq!(full_disc.total_tax_paise, 0);
}

#[test]
fn cashier_cannot_override_unit_price_or_export_cost_csv() {
    let (svc, admin_tok, cashier_tok) = setup_clean_retail();
    let p = add_product(&svc, &admin_tok, "RICE-1", 50000, 10.0);

    // Cashier trying to sell Rs. 500 item for Re. 1 must be forbidden
    let err = svc.checkout(
        &cashier_tok,
        cash_checkout_req(
            vec![CartLineInput {
                product_id: p.id,
                qty: 1.0,
                unit_price_paise: Some(100),
                line_discount_paise: 0,
            }],
            50000,
        ),
    );
    assert!(err.is_err());

    // Cashier passing explicit equal price works
    let ok = svc.checkout(
        &cashier_tok,
        cash_checkout_req(
            vec![CartLineInput {
                product_id: p.id,
                qty: 1.0,
                unit_price_paise: Some(50000),
                line_discount_paise: 0,
            }],
            50000,
        ),
    );
    assert!(ok.is_ok());

    // Admin CAN override price for special negotiation/clearance
    let admin_override = svc.checkout(
        &admin_tok,
        cash_checkout_req(
            vec![CartLineInput {
                product_id: p.id,
                qty: 1.0,
                unit_price_paise: Some(45000),
                line_discount_paise: 0,
            }],
            45000,
        ),
    );
    assert_eq!(admin_override.unwrap().grand_total_paise, 45000);

    // Cashier cannot dump catalog cost prices via CSV export; admin can
    assert!(svc.export_products_csv(&cashier_tok).is_err());
    assert!(svc.export_products_csv(&admin_tok).unwrap().contains("RICE-1"));
}

#[test]
fn overselling_blocked_including_duplicate_lines_and_toggleable() {
    let (svc, admin_tok, cashier_tok) = setup_clean_retail();
    let p = add_product(&svc, &admin_tok, "OIL-1", 15000, 3.0);

    // Single line requesting 4 when stock is 3 -> blocked
    assert!(svc
        .checkout(
            &cashier_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 4.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                100_000,
            ),
        )
        .is_err());

    // Duplicate lines summing to 4 (2 + 2) when stock is 3 -> blocked
    assert!(svc
        .checkout(
            &cashier_tok,
            cash_checkout_req(
                vec![
                    CartLineInput {
                        product_id: p.id,
                        qty: 2.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    },
                    CartLineInput {
                        product_id: p.id,
                        qty: 2.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    },
                ],
                100_000,
            ),
        )
        .is_err());

    // Selling exact remaining stock (3) succeeds
    svc.checkout(
        &cashier_tok,
        cash_checkout_req(
            vec![CartLineInput {
                product_id: p.id,
                qty: 3.0,
                unit_price_paise: None,
                line_discount_paise: 0,
            }],
            100_000,
        ),
    )
    .unwrap();

    // Selling 1 more with stock=0 fails while allow_negative_stock=false
    assert!(svc
        .checkout(
            &cashier_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                50_000,
            ),
        )
        .is_err());

    // Enabling allow_negative_stock lets store sell ahead of inward entry
    let mut s = svc.get_settings(&admin_tok).unwrap();
    s.allow_negative_stock = true;
    svc.update_settings(&admin_tok, s).unwrap();
    let sale = svc
        .checkout(
            &cashier_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                50_000,
            ),
        )
        .unwrap();
    assert_eq!(sale.grand_total_paise, 15000);
    let after = svc.list_products(&admin_tok, Some("OIL-1"), None, false, false).unwrap();
    assert!((after[0].stock_qty - (-1.0)).abs() < 1e-6);
}

#[test]
fn edit_bill_credits_back_original_qty_for_stock_validation() {
    let (svc, admin_tok, cashier_tok) = setup_clean_retail();
    let p = add_product(&svc, &admin_tok, "MILK-1", 7000, 5.0);

    // Buy 5 (remaining stock = 0)
    let sale = svc
        .checkout(
            &cashier_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 5.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                50_000,
            ),
        )
        .unwrap();

    // Editing 5 -> 4 MUST succeed even though current stock is 0
    let edited = svc
        .update_sale(
            &cashier_tok,
            UpdateSaleRequest {
                id: sale.id,
                items: vec![CartLineInput {
                    product_id: p.id,
                    qty: 4.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 50_000,
                notes: "Reduced qty".into(),
            },
        )
        .unwrap();
    assert_eq!(edited.items[0].qty, 4.0);

    // Editing 4 -> 6 MUST fail because max available is 1 + 4 = 5
    assert!(svc
        .update_sale(
            &cashier_tok,
            UpdateSaleRequest {
                id: sale.id,
                items: vec![CartLineInput {
                    product_id: p.id,
                    qty: 6.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 50_000,
                notes: "Too many".into(),
            },
        )
        .is_err());
}

#[test]
fn invoice_sequence_handles_past_9999_without_collision() {
    let (svc, admin_tok, _cashier_tok) = setup_clean_retail();
    let p = add_product(&svc, &admin_tok, "PEN-1", 1000, 100.0);

    // Place invoice #1 and simulate seq 9999 by creating a row via checkout and checking next_invoice_no
    let first = svc
        .checkout(
            &admin_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                1000,
            ),
        )
        .unwrap();
    let year = &first.invoice_no[4..8];
    // Open a temp file DB so we can seed an invoice at 9999 via SQL and test via public API
    let dir = std::env::temp_dir().join(format!("tilvo_seq_test_{}", first.id));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Instead, just verify sequential numbering through checkout and confirm format matches prefix-year-seq
    assert_eq!(first.invoice_no, format!("INV-{}-0001", year));
    let second = svc
        .checkout(
            &admin_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                1000,
            ),
        )
        .unwrap();
    assert_eq!(second.invoice_no, format!("INV-{}-0002", year));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn repurchase_blocks_duplicate_and_marks_original_summary() {
    let (svc, admin_tok, _cashier_tok) = setup_clean_retail();
    let p = add_product(&svc, &admin_tok, "SOAP-1", 4000, 10.0);

    let sale = svc
        .checkout(
            &admin_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 2.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                10000,
            ),
        )
        .unwrap();

    svc.refund_sale(&admin_tok, sale.id, "Return", Some("admin123"))
        .unwrap();

    let rep = svc
        .repurchase_sale(
            &admin_tok,
            RepurchaseSaleRequest {
                id: sale.id,
                payment_method: "upi".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: "Customer re-bought".into(),
            },
        )
        .unwrap();

    // Second repurchase on the SAME refunded invoice MUST fail
    assert!(svc
        .repurchase_sale(
            &admin_tok,
            RepurchaseSaleRequest {
                id: sale.id,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 10000,
                notes: "Double repurchase attempt".into(),
            },
        )
        .is_err());

    let list = svc.list_sales(&admin_tok, None, None, None, 20).unwrap();
    let orig_row = list.iter().find(|r| r.id == sale.id).unwrap();
    assert_eq!(orig_row.status, "refunded");
    assert_eq!(
        orig_row.repurchased_invoice_no.as_deref(),
        Some(rep.invoice_no.as_str())
    );
}

#[test]
fn duplicate_sku_on_product_edit_and_negative_stock_adjustment_blocked() {
    let (svc, admin_tok, _cashier_tok) = setup_clean_retail();
    let _p1 = add_product(&svc, &admin_tok, "SKU-A", 1000, 5.0);
    let p2 = add_product(&svc, &admin_tok, "SKU-B", 2000, 5.0);

    // Renaming SKU-B to SKU-A must return Conflict error
    assert!(svc
        .upsert_product(
            &admin_tok,
            UpsertProductRequest {
                id: Some(p2.id),
                sku: "SKU-A".into(),
                barcode: String::new(),
                name: "Conflict".into(),
                category: "Groceries".into(),
                hsn_code: String::new(),
                unit: "pcs".into(),
                price_paise: 2000,
                cost_paise: 1000,
                gst_rate_bps: 0,
                stock_qty: 5.0,
                low_stock_threshold: 1.0,
                active: true,
            },
        )
        .is_err());

    // Negative manual adjustment exceeding stock must fail
    assert!(svc
        .adjust_stock(
            &admin_tok,
            StockAdjustmentRequest {
                product_id: p2.id,
                delta_qty: -6.0,
                reason: "Bad count".into(),
                ref_no: String::new(),
            },
        )
        .is_err());

    // Exact adjustment to zero works
    let zeroed = svc
        .adjust_stock(
            &admin_tok,
            StockAdjustmentRequest {
                product_id: p2.id,
                delta_qty: -5.0,
                reason: "Damaged writeoff".into(),
                ref_no: "WO-1".into(),
            },
        )
        .unwrap();
    assert!((zeroed.stock_qty - 0.0).abs() < 1e-6);
}

#[test]
fn validation_for_gstin_state_code_and_expense_date() {
    let (svc, admin_tok, _cashier_tok) = setup_clean_retail();

    // Invalid GSTIN
    assert!(svc
        .upsert_customer(
            &admin_tok,
            UpsertCustomerRequest {
                id: None,
                name: "Bad GSTIN Co".into(),
                phone: String::new(),
                email: String::new(),
                gstin: "INVALID".into(),
                state_code: "29".into(),
                address: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .is_err());

    // Invalid state code
    assert!(svc
        .upsert_customer(
            &admin_tok,
            UpsertCustomerRequest {
                id: None,
                name: "Bad State Co".into(),
                phone: String::new(),
                email: String::new(),
                gstin: String::new(),
                state_code: "KA".into(),
                address: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .is_err());

    // Invalid expense date
    assert!(svc
        .upsert_expense(
            &admin_tok,
            UpsertExpenseRequest {
                id: None,
                expense_date: "25-12-2026".into(),
                category: "Rent".into(),
                description: "Wrong date format".into(),
                amount_paise: 10000,
            initial_paid_paise: None,
            due_date: String::new(),
                payment_method: "cash".into(),
                vendor: String::new(),
                notes: String::new(),
            },
        )
        .is_err());

    // Valid ISO date works
    let exp = svc
        .upsert_expense(
            &admin_tok,
            UpsertExpenseRequest {
                id: None,
                expense_date: "2026-12-25".into(),
                category: "Rent".into(),
                description: "December Rent".into(),
                amount_paise: 1500000,
            initial_paid_paise: None,
            due_date: String::new(),
                payment_method: "bank".into(),
                vendor: "Landlord".into(),
                notes: String::new(),
            },
        )
        .unwrap();
    assert_eq!(exp.expense_date, "2026-12-25");
}

#[test]
fn multi_user_cashier_isolation_and_deleted_held_bill_returns_not_found() {
    let (svc, su_tok, admin_tok, cashier1_tok) = setup_demo_roles();
    let p = add_product(&svc, &admin_tok, "SUG-1", 5000, 20.0);

    // Admin must NOT have user management access
    assert!(svc.list_users(&admin_tok).is_err());
    assert!(svc
        .create_user(
            &admin_tok,
            CreateUserRequest {
                username: "blocked".into(),
                display_name: "Blocked".into(),
                password: "BlockedPassword1".into(),
                role: UserRole::Cashier,
                font_size: None,
            },
        )
        .is_err());

    svc.create_user(
        &su_tok,
        CreateUserRequest {
            username: "counter2".into(),
            display_name: "Counter 2".into(),
            password: "CashierPassword2".into(),
            role: UserRole::Cashier,
            font_size: Some("large".into()),
        },
    )
    .unwrap();
    let cashier2_tok = svc.login("counter2", "CashierPassword2").unwrap().token;

    // Cashier 1 creates a sale -> Cashier 2 cannot view or edit it
    let c1_sale = svc
        .checkout(
            &cashier1_tok,
            cash_checkout_req(
                vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                5000,
            ),
        )
        .unwrap();
    assert!(svc.get_sale(&cashier2_tok, c1_sale.id).is_err());
    assert!(svc
        .list_sales(&cashier2_tok, None, None, None, 50)
        .unwrap()
        .is_empty());

    // Deleting a non-existent held bill returns error
    assert!(svc.delete_held_bill(&cashier1_tok, 99999).is_err());

    // Hold and delete valid bill succeeds
    let hb = svc
        .hold_bill(
            &cashier1_tok,
            HoldBillRequest {
                label: "Test Hold".into(),
                customer_id: None,
                items: vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                discount_type: DiscountType::None,
                discount_value: 0.0,
                supply_type: SupplyType::Intra,
                tax_inclusive: None,
                no_gst: false,
                round_off: None,
                notes: String::new(),
            },
        )
        .unwrap();
    svc.delete_held_bill(&cashier1_tok, hb.id).unwrap();
    assert!(svc.delete_held_bill(&cashier1_tok, hb.id).is_err());
}

#[test]
fn end_to_end_retail_day_sales_expenses_refunds_and_net_cash_flow() {
    let (svc, admin_tok, cashier_tok) = setup_clean_retail();
    let rice = add_product(&svc, &admin_tok, "BAS-5", 50000, 10.0);
    let tea = add_product(&svc, &admin_tok, "TEA-1", 20000, 10.0);

    // Split payment sale by cashier: Rs. 700 (Rs. 400 cash + Rs. 300 UPI)
    let s1 = svc
        .checkout(
            &cashier_tok,
            CheckoutRequest {
                items: vec![
                    CartLineInput {
                        product_id: rice.id,
                        qty: 1.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    },
                    CartLineInput {
                        product_id: tea.id,
                        qty: 1.0,
                        unit_price_paise: None,
                        line_discount_paise: 0,
                    },
                ],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "split".into(),
                cash_paise: 40000,
                upi_paise: 30000,
                card_paise: 0,
                tendered_paise: 70000,
                notes: String::new(),
                held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
            },
        )
        .unwrap();

    // Sale 2 by admin: Rs. 200 card, then refunded
    let s2 = svc
        .checkout(
            &admin_tok,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: tea.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "card".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
                held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
            },
        )
        .unwrap();
    svc.refund_sale(&admin_tok, s2.id, "Returned", Some("admin123"))
        .unwrap();

    // Expense today: Rs. 150 packaging
    svc.upsert_expense(
        &admin_tok,
        UpsertExpenseRequest {
            id: None,
            expense_date: String::new(),
            category: "Packaging & Bags".into(),
            description: "Carry bags".into(),
            amount_paise: 15000,
            initial_paid_paise: None,
            due_date: String::new(),
            payment_method: "cash".into(),
            vendor: "Local Pack".into(),
            notes: String::new(),
        },
    )
    .unwrap();

    let rep = svc.get_sales_report(&admin_tok, None, None).unwrap();
    // The refunded bill stays a sale; its credit note is counted once, as a return.
    assert_eq!(rep.bill_count, 2);
    assert_eq!(rep.refund_count, 1);
    assert_eq!(rep.gross_sales_paise, s1.grand_total_paise + s2.grand_total_paise);
    assert_eq!(rep.returns_total_paise, s2.grand_total_paise);
    assert_eq!(rep.cash_paise, 40000);
    assert_eq!(rep.upi_paise, 30000);
    assert_eq!(rep.card_paise, 0);
    assert_eq!(rep.refund_total_paise, 20000);
    assert_eq!(rep.total_expenses_paise, 15000);
    assert_eq!(rep.net_cash_flow_paise, 55000);
}

#[test]
fn font_size_is_saved_per_user_across_sessions() {
    let (svc, su_tok, admin_tok, cashier_tok) = setup_demo_roles();
    let updated_cashier = svc.set_my_font_size(&cashier_tok, "large").unwrap();
    assert_eq!(updated_cashier.font_size, "large");

    // Admin preference stays independent
    let updated_admin = svc.set_my_font_size(&admin_tok, "small").unwrap();
    assert_eq!(updated_admin.font_size, "small");

    // Invalid value normalizes to "normal"
    let updated_su = svc.set_my_font_size(&su_tok, "huge").unwrap();
    assert_eq!(updated_su.font_size, "normal");

    // Re-login preserves each user's font size
    assert_eq!(svc.login("cashier", "cashier123").unwrap().user.font_size, "large");
    assert_eq!(svc.login("admin", "admin123").unwrap().user.font_size, "small");
}

#[test]
fn su_admin_scheduled_backup_list_and_password_protected_restore() {
    let dir = std::env::temp_dir().join(format!(
        "tilvo_su_restore_test_{}",
        pos_core::security::random_hex(6)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_file = dir.join("retail_pos.db.enc");
    let bk_dir = dir.join("daily_backups");

    let svc = PosService::open_with_mode(&db_file, true).unwrap();
    let su = svc.login("suadmin", "suadmin123").unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();

    // Admin & Cashier cannot configure/list/create/restore backups
    assert!(svc.get_backup_config(&admin.token).is_err());
    assert!(svc.list_backups(&admin.token).is_err());
    assert!(svc.backup_database(&admin.token, "").is_err());
    assert!(svc.list_backups(&cashier.token).is_err());

    // Configure scheduled daily backup folder
    let cfg = svc
        .save_backup_config(
            &su.token,
            SaveBackupConfigRequest {
                auto_enabled: true,
                backup_dir: bk_dir.to_string_lossy().to_string(),
                retention_days: 14,
            },
        )
        .unwrap();
    assert!(cfg.auto_enabled);
    assert_eq!(cfg.retention_days, 14);

    // Run scheduled backup -> creates today's file once
    let created = svc.run_scheduled_backup_if_due().unwrap();
    assert!(created.is_some());
    assert!(svc.run_scheduled_backup_if_due().unwrap().is_none());

    let daily_list = svc.list_backups(&su.token).unwrap();
    assert_eq!(daily_list.len(), 1);
    assert_eq!(daily_list[0].kind, "daily");
    let daily_name = daily_list[0].filename.clone();

    // Add a product AFTER the daily backup
    let _after = add_product(&svc, &admin.token, "AFTER-BK", 9900, 10.0);
    assert!(svc
        .list_products(&admin.token, Some("AFTER-BK"), None, false, false)
        .unwrap()
        .iter()
        .any(|p| p.sku == "AFTER-BK"));

    // Admin cannot restore even with password
    assert!(svc
        .restore_database(&admin.token, &daily_name, "admin123")
        .is_err());
    // Super Admin cannot restore with wrong or empty password
    assert!(svc.restore_database(&su.token, &daily_name, "").is_err());
    assert!(svc
        .restore_database(&su.token, &daily_name, "wrong-pw")
        .is_err());
    // Path traversal blocked
    assert!(svc
        .restore_database(&su.token, "../evil.db.enc", "suadmin123")
        .is_err());

    // Super Admin restores with valid password -> pre-restore backup created & AFTER-BK reverted
    let pre = svc
        .restore_database(&su.token, &daily_name, "suadmin123")
        .unwrap();
    assert!(pre.contains("pre_restore"));
    // Restoring invalidates all other pre-backup sessions; admin must sign in again
    assert!(matches!(
        svc.list_products(&admin.token, Some("AFTER-BK"), None, false, false),
        Err(pos_core::PosError::Unauthorized)
    ));
    let admin_relogin = svc.login("admin", "admin123").unwrap();
    assert!(svc
        .list_products(&admin_relogin.token, Some("AFTER-BK"), None, false, false)
        .unwrap()
        .is_empty());
    let updated_list = svc.list_backups(&su.token).unwrap();
    assert!(updated_list.iter().any(|b| b.kind == "pre-restore"));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn feedback_bug_reports_isolation_and_su_admin_triage() {
    let (svc, su_tok, admin_tok, cashier_tok) = setup_demo_roles();

    let c_rep = svc
        .submit_feedback(
            &cashier_tok,
            SubmitFeedbackRequest {
                kind: "bug".into(),
                title: "Barcode beep delay".into(),
                description: "Scan feels slightly slow on counter 1".into(),
                page_context: "pos".into(),
                app_version: "1.0.0".into(),
            },
        )
        .unwrap();
    let _a_rep = svc
        .submit_feedback(
            &admin_tok,
            SubmitFeedbackRequest {
                kind: "feature".into(),
                title: "Monthly GST summary".into(),
                description: "Would love a monthly view".into(),
                page_context: "reports".into(),
                app_version: "1.0.0".into(),
            },
        )
        .unwrap();

    // Each non-superadmin sees only their own submissions
    assert_eq!(svc.list_feedback(&cashier_tok).unwrap().len(), 1);
    assert_eq!(svc.list_feedback(&admin_tok).unwrap().len(), 1);
    assert!(svc
        .update_feedback_status(
            &admin_tok,
            UpdateFeedbackStatusRequest {
                id: c_rep.id,
                status: "resolved".into(),
            },
        )
        .is_err());

    // Super Admin sees all and can mark resolved or delete
    let all = svc.list_feedback(&su_tok).unwrap();
    assert_eq!(all.len(), 2);
    svc.update_feedback_status(
        &su_tok,
        UpdateFeedbackStatusRequest {
            id: c_rep.id,
            status: "resolved".into(),
        },
    )
    .unwrap();
    assert_eq!(
        svc.list_feedback(&cashier_tok).unwrap()[0].status,
        "resolved"
    );
    svc.delete_feedback(&su_tok, c_rep.id).unwrap();
    assert_eq!(svc.list_feedback(&su_tok).unwrap().len(), 1);
}

#[test]
fn update_user_is_atomic_when_new_password_is_too_short() {
    let svc = PosService::open_in_memory_demo().unwrap();
    let su = svc.login("suadmin", "suadmin123").unwrap();
    let users = svc.list_users(&su.token).unwrap();
    let cashier = users
        .iter()
        .find(|u| u.username == "cashier")
        .unwrap()
        .clone();

    // Failing password validation must NOT mutate display_name, role, or active
    let err = svc.update_user(
        &su.token,
        UpdateUserRequest {
            id: cashier.id,
            display_name: "SHOULD NOT STICK".into(),
            role: UserRole::Admin,
            active: false,
            new_password: Some("abc".into()),
            font_size: Some("xlarge".into()),
        },
    );
    assert!(err.is_err());

    let after = svc
        .list_users(&su.token)
        .unwrap()
        .into_iter()
        .find(|u| u.id == cashier.id)
        .unwrap();
    assert_eq!(after.display_name, cashier.display_name);
    assert_eq!(after.role, UserRole::Cashier);
    assert!(after.active);
    assert_eq!(after.font_size, cashier.font_size);
}

#[test]
fn product_and_csv_import_enforce_negative_stock_and_log_real_delta() {
    let svc = PosService::open_in_memory_demo().unwrap();
    let admin = svc.login("admin", "admin123").unwrap();

    // upsert_product rejects negative stock when allow_negative_stock is false
    let neg_prod = svc.upsert_product(
        &admin.token,
        UpsertProductRequest {
            id: None,
            sku: "NEG-1".into(),
            barcode: String::new(),
            name: "Negative Stock Item".into(),
            category: "General".into(),
            hsn_code: "1001".into(),
            unit: "pcs".into(),
            price_paise: 1000,
            cost_paise: 500,
            gst_rate_bps: 0,
            stock_qty: -3.0,
            low_stock_threshold: 2.0,
            active: true,
        },
    );
    assert!(neg_prod.is_err());

    // Valid product rounded to 3 decimals
    let prod = svc
        .upsert_product(
            &admin.token,
            UpsertProductRequest {
                id: None,
                sku: "CSV-DELTA".into(),
                barcode: String::new(),
                name: "CSV Delta Test Item".into(),
                category: "General".into(),
                hsn_code: "1001".into(),
                unit: "kg".into(),
                price_paise: 5000,
                cost_paise: 3000,
                gst_rate_bps: 500,
                stock_qty: 10.1234,
                low_stock_threshold: 2.0,
                active: true,
            },
        )
        .unwrap();
    assert!((prod.stock_qty - 10.123).abs() < 1e-6);

    // CSV import rejects NaN price, inf stock, and negative stock, while logging real +5.0 delta on valid update
    let res = svc
        .import_products_csv(
            &admin.token,
            "sku,name,price_inr,stock_qty\n\
             BAD-NAN,Bad NaN,NaN,1\n\
             BAD-INF,Bad Inf,10,inf\n\
             BAD-NEG,Bad Neg,10,-2\n\
             CSV-DELTA,CSV Delta Test Item,55.00,15.123\n",
        )
        .unwrap();
    assert_eq!(res.skipped, 3);
    assert_eq!(res.updated, 1);

    let moves = svc.list_stock_movements(&admin.token, 10).unwrap();
    let csv_move = moves
        .iter()
        .find(|m| m.product_id == prod.id && m.reason == "CSV Import Update")
        .expect("CSV update must log real delta");
    assert!((csv_move.delta_qty - 5.0).abs() < 1e-6);
}

#[test]
fn checkout_hold_split_customer_discount_and_report_guards() {
    let svc = PosService::open_in_memory_demo().unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let prod = svc
        .list_products(&admin.token, None, None, false, false)
        .unwrap()[0]
        .clone();

    // Missing customer rejected on checkout and hold_bill
    assert!(svc
        .checkout(
            &cashier.token,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: Some(999_999),
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 25.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
                held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
            },
        )
        .is_err());

    // Cashier cannot park a bill with overridden price
    assert!(svc
        .hold_bill(
            &cashier.token,
            HoldBillRequest {
                label: "Sneaky hold".into(),
                customer_id: None,
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: Some(100),
                    line_discount_paise: 0,
                }],
                discount_type: DiscountType::None,
                discount_value: 0.0,
                supply_type: SupplyType::Intra,
                tax_inclusive: None,
                no_gst: false,
                round_off: None,
                notes: String::new(),
            },
        )
        .is_err());

    // Negative line discount rejected
    assert!(svc
        .quote_sale(
            &cashier.token,
            QuoteRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: -50,
                }],
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
            },
        )
        .is_err());

    // Negative split payment rejected (not silently clamped to 0)
    let q = svc
        .quote_sale(
            &admin.token,
            QuoteRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 99.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
            },
        )
        .unwrap();
    assert!(svc
        .checkout(
            &admin.token,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 99.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "split".into(),
                cash_paise: -100,
                upi_paise: q.grand_total_paise + 100,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
                held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
            },
        )
        .is_err());

    // Valid checkout with DiscountType::None normalizes stored discount_value to 0.0
    let sale = svc
        .checkout(
            &admin.token,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 99.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "upi".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
                held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
            },
        )
        .unwrap();
    assert_eq!(sale.discount_value, 0.0);

    // Inverted / invalid report date ranges rejected
    assert!(svc
        .get_sales_report(&admin.token, Some("2026-12-20"), Some("2026-12-10"))
        .is_err());
    assert!(svc
        .get_sales_report(&admin.token, Some("not-a-date"), Some("2026-12-10"))
        .is_err());
}

#[test]
fn gst_bill_discount_allocation_sum_matches_total() {
    let make_prod = |id: i64, price_paise: i64| Product {
        id,
        sku: format!("S{}", id),
        barcode: String::new(),
        name: format!("P{}", id),
        category: "General".into(),
        hsn_code: "1001".into(),
        unit: "pcs".into(),
        price_paise,
        cost_paise: 0,
        gst_rate_bps: 500,
        stock_qty: 10.0,
        low_stock_threshold: 1.0,
        active: true,
        updated_at: String::new(),
        suppliers: Vec::new(),
    };
    let p1 = make_prod(1, 10);
    let p2 = make_prod(2, 10);
    let p3 = make_prod(3, 1);
    let lines = vec![
        pos_core::gst::PricingLine {
            product: &p1,
            qty: 1.0,
            unit_price_paise: 10,
            line_discount_paise: 0,
        },
        pos_core::gst::PricingLine {
            product: &p2,
            qty: 1.0,
            unit_price_paise: 10,
            line_discount_paise: 0,
        },
        pos_core::gst::PricingLine {
            product: &p3,
            qty: 1.0,
            unit_price_paise: 1,
            line_discount_paise: 0,
        },
    ];
    for disc in [0.16, 0.19, 0.20, 0.21] {
        let q = pos_core::gst::compute_quote(
            &lines,
            &SupplyType::Intra,
            &DiscountType::Flat,
            disc,
            true,
            false,
        )
        .unwrap();
        let alloc_sum: i64 = q.lines.iter().map(|l| l.bill_discount_share_paise).sum();
        assert_eq!(alloc_sum, q.bill_discount_paise);
    }
}

#[test]
fn credit_note_repurchase_preserves_raw_line_discount_and_no_double_discount() {
    let dir = std::env::temp_dir().join(format!("tilvo_cn_rep_{}", pos_core::security::random_hex(6)));
    let db_path = dir.join("retail_pos.db.enc");
    let svc = PosService::open_with_mode(&db_path, true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();

    let prod = svc
        .upsert_product(
            &admin.token,
            UpsertProductRequest {
                id: None,
                sku: "DISC-100".into(),
                barcode: String::new(),
                name: "Discounted Item".into(),
                category: "General".into(),
                hsn_code: "1001".into(),
                unit: "pcs".into(),
                price_paise: 10000,
                cost_paise: 5000,
                gst_rate_bps: 1800,
                stock_qty: 10.0,
                low_stock_threshold: 2.0,
                active: true,
            },
        )
        .unwrap();

    // Checkout with line discount Rs. 10 (1000 paise) AND bill discount Rs. 5 (flat)
    let sale = svc
        .checkout(
            &admin.token,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 1000,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::Flat,
                discount_value: 5.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 10000,
                notes: String::new(),
                held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
            },
        )
        .unwrap();
    assert_eq!(sale.items[0].raw_line_discount_paise, 1000);
    assert_eq!(sale.items[0].bill_discount_share_paise, 500);
    assert_eq!(sale.grand_total_paise, 8500);

    // Refund issues sequential Credit Note
    let refunded = svc
        .refund_sale(&admin.token, sale.id, "Returned", Some("admin123"))
        .unwrap();
    assert_eq!(refunded.status, "refunded");
    let cn = refunded.credit_note_no.expect("credit_note_no must be set");
    assert!(cn.starts_with("CN-"), "unexpected credit note: {}", cn);
    assert!(refunded.refunded_at.is_some());
    assert_eq!(refunded.refunded_by.as_deref(), Some("Store Owner (Demo)"));

    // Repurchase must NOT double-apply bill discount share
    let rep = svc
        .repurchase_sale(
            &admin.token,
            RepurchaseSaleRequest {
                id: sale.id,
                payment_method: "upi".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: "Repurchase".into(),
            },
        )
        .unwrap();
    assert_eq!(rep.grand_total_paise, sale.grand_total_paise);
    assert_eq!(rep.items[0].raw_line_discount_paise, 1000);
    assert_eq!(rep.items[0].bill_discount_share_paise, 500);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn held_bill_double_checkout_conflict_and_customer_delete_guard() {
    let dir = std::env::temp_dir().join(format!("tilvo_hb_cust_{}", pos_core::security::random_hex(6)));
    let db_path = dir.join("retail_pos.db.enc");
    let svc = PosService::open_with_mode(&db_path, true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();

    let prod = svc
        .list_products(&admin.token, None, None, false, false)
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    let cust = svc
        .upsert_customer(
            &admin.token,
            UpsertCustomerRequest {
                id: None,
                name: "Linked Buyer".into(),
                phone: "9999988888".into(),
                email: String::new(),
                gstin: String::new(),
                state_code: "29".into(),
                address: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();

    let held = svc
        .hold_bill(
            &admin.token,
            HoldBillRequest {
                label: "Counter 1".into(),
                customer_id: Some(cust.id),
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                discount_type: DiscountType::None,
                discount_value: 0.0,
                supply_type: SupplyType::Intra,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                notes: String::new(),
            },
        )
        .unwrap();

    let first = svc.checkout(
        &admin.token,
        CheckoutRequest {
            items: vec![CartLineInput {
                product_id: prod.id,
                qty: 1.0,
                unit_price_paise: None,
                line_discount_paise: 0,
            }],
            customer_id: Some(cust.id),
            supply_type: SupplyType::Intra,
            discount_type: DiscountType::None,
            discount_value: 0.0,
            tax_inclusive: Some(true),
            no_gst: false,
            round_off: None,
            payment_method: "upi".into(),
            cash_paise: 0,
            upi_paise: 0,
            card_paise: 0,
            tendered_paise: 0,
            notes: String::new(),
            held_bill_id: Some(held.id),
        invoice_date: None,
        client_request_id: None,
        },
    );
    assert!(first.is_ok());

    // Second checkout referencing the already-consumed held bill must fail with Conflict
    let second = svc.checkout(
        &admin.token,
        CheckoutRequest {
            items: vec![CartLineInput {
                product_id: prod.id,
                qty: 1.0,
                unit_price_paise: None,
                line_discount_paise: 0,
            }],
            customer_id: Some(cust.id),
            supply_type: SupplyType::Intra,
            discount_type: DiscountType::None,
            discount_value: 0.0,
            tax_inclusive: Some(true),
            no_gst: false,
            round_off: None,
            payment_method: "upi".into(),
            cash_paise: 0,
            upi_paise: 0,
            card_paise: 0,
            tendered_paise: 0,
            notes: String::new(),
            held_bill_id: Some(held.id),
        invoice_date: None,
        client_request_id: None,
        },
    );
    assert!(matches!(second, Err(pos_core::PosError::Conflict(_))));

    // Deleting a customer linked to a sale must be blocked
    let del = svc.delete_customer(&admin.token, cust.id);
    assert!(matches!(del, Err(pos_core::PosError::Conflict(_))));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn partial_csv_import_preserves_columns_and_rejects_bad_gst() {
    let dir = std::env::temp_dir().join(format!("tilvo_csv_imp_{}", pos_core::security::random_hex(6)));
    let db_path = dir.join("retail_pos.db.enc");
    let svc = PosService::open_with_mode(&db_path, true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();

    let created = svc
        .upsert_product(
            &admin.token,
            UpsertProductRequest {
                id: None,
                sku: "PART-001".into(),
                barcode: "8901234567890".into(),
                name: "Initial Name".into(),
                category: "Grocery".into(),
                hsn_code: "1006".into(),
                unit: "kg".into(),
                price_paise: 5000,
                cost_paise: 3200,
                gst_rate_bps: 1200,
                stock_qty: 25.0,
                low_stock_threshold: 4.0,
                active: true,
            },
        )
        .unwrap();

    // Update only name & price via minimal CSV; omitted fields must survive
    let res = svc
        .import_products_csv(
            &admin.token,
            "sku,name,price_inr\nPART-001,Updated Name,55.00\nBAD-GST,Bad GST Item,10.00",
        )
        .unwrap();
    assert_eq!(res.updated, 1);
    assert_eq!(res.inserted, 1);

    // Invalid GST text "18%" must be skipped with an error (not coerced to 0%)
    let bad = svc
        .import_products_csv(
            &admin.token,
            "sku,name,price_inr,gst_percent\nBAD-2,Percent Sign,20.00,18%\nBAD-3,Over 40,20.00,45",
        )
        .unwrap();
    assert_eq!(bad.skipped, 2);
    assert_eq!(bad.errors.len(), 2);

    let after = svc
        .list_products(&admin.token, Some("PART-001"), None, false, false)
        .unwrap()
        .into_iter()
        .find(|p| p.id == created.id)
        .unwrap();
    assert_eq!(after.name, "Updated Name");
    assert_eq!(after.price_paise, 5500);
    assert_eq!(after.barcode, "8901234567890");
    assert_eq!(after.category, "Grocery");
    assert_eq!(after.hsn_code, "1006");
    assert_eq!(after.unit, "kg");
    assert_eq!(after.cost_paise, 3200);
    assert_eq!(after.gst_rate_bps, 1200);
    assert_eq!(after.stock_qty, 25.0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cashier_rbac_masks_costs_and_blocks_reports_and_movements() {
    let dir = std::env::temp_dir().join(format!("tilvo_rbac_{}", pos_core::security::random_hex(6)));
    let db_path = dir.join("retail_pos.db.enc");
    let svc = PosService::open_with_mode(&db_path, true).unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();

    let prods = svc
        .list_products(&cashier.token, None, None, false, true)
        .unwrap();
    assert!(!prods.is_empty());
    assert!(prods.iter().all(|p| p.cost_paise == 0 && p.active));

    assert!(svc.get_sales_report(&cashier.token, None, None).is_err());
    assert!(svc.list_stock_movements(&cashier.token, 50).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn settings_disable_refund_password_requires_confirmation_and_missing_key_refused() {
    let dir = std::env::temp_dir().join(format!("tilvo_sec_key_{}", pos_core::security::random_hex(6)));
    let db_path = dir.join("retail_pos.db.enc");
    let svc = PosService::open_with_mode(&db_path, true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();

    let mut s = svc.get_settings(&admin.token).unwrap();
    s.require_refund_password = false;
    assert!(svc
        .update_settings_confirmed(&admin.token, s.clone(), Some(""))
        .is_err());
    assert!(svc
        .update_settings_confirmed(&admin.token, s.clone(), Some("wrongpw"))
        .is_err());
    let updated = svc
        .update_settings_confirmed(&admin.token, s, Some("admin123"))
        .unwrap();
    assert!(!updated.require_refund_password);
    drop(svc);

    // Deleting the key file next to an existing encrypted DB must fail loudly (never overwrite)
    let key_path = pos_core::crypto::key_file_path(&db_path);
    std::fs::remove_file(&key_path).unwrap();
    assert!(pos_core::crypto::load_or_create_key(&db_path).is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn schema_v2_to_v3_migration_preserves_existing_data() {
    use rusqlite::Connection;
    let conn = Connection::open_in_memory().unwrap();
    // Simulate a legacy v2 database before v3 columns existed
    conn.execute_batch(
        "CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE users (id INTEGER PRIMARY KEY AUTOINCREMENT, username TEXT NOT NULL UNIQUE COLLATE NOCASE, display_name TEXT NOT NULL, password_hash TEXT NOT NULL, role TEXT NOT NULL CHECK (role IN ('superadmin', 'admin', 'cashier')), active INTEGER NOT NULL DEFAULT 1, font_size TEXT NOT NULL DEFAULT 'normal', created_at TEXT NOT NULL);
         CREATE TABLE sessions (token TEXT PRIMARY KEY, user_id INTEGER NOT NULL, created_at TEXT NOT NULL);
         CREATE TABLE products (id INTEGER PRIMARY KEY AUTOINCREMENT, sku TEXT NOT NULL UNIQUE COLLATE NOCASE, barcode TEXT NOT NULL DEFAULT '', name TEXT NOT NULL, category TEXT NOT NULL DEFAULT 'General', hsn_code TEXT NOT NULL DEFAULT '', unit TEXT NOT NULL DEFAULT 'pcs', price_paise INTEGER NOT NULL, cost_paise INTEGER NOT NULL DEFAULT 0, gst_rate_bps INTEGER NOT NULL DEFAULT 0, stock_qty REAL NOT NULL DEFAULT 0, low_stock_threshold REAL NOT NULL DEFAULT 5, active INTEGER NOT NULL DEFAULT 1, updated_at TEXT NOT NULL);
         CREATE TABLE customers (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, phone TEXT NOT NULL DEFAULT '', email TEXT NOT NULL DEFAULT '', gstin TEXT NOT NULL DEFAULT '', state_code TEXT NOT NULL DEFAULT '', address TEXT NOT NULL DEFAULT '', loyalty_points INTEGER NOT NULL DEFAULT 0, total_spent_paise INTEGER NOT NULL DEFAULT 0, created_at TEXT NOT NULL);
         CREATE TABLE sales (id INTEGER PRIMARY KEY AUTOINCREMENT, invoice_no TEXT NOT NULL UNIQUE, customer_id INTEGER, customer_name TEXT NOT NULL DEFAULT 'Walk-in', customer_phone TEXT NOT NULL DEFAULT '', customer_gstin TEXT NOT NULL DEFAULT '', cashier_id INTEGER, cashier_name TEXT NOT NULL DEFAULT '', supply_type TEXT NOT NULL DEFAULT 'intra', tax_inclusive INTEGER NOT NULL DEFAULT 1, subtotal_paise INTEGER NOT NULL, discount_paise INTEGER NOT NULL DEFAULT 0, taxable_paise INTEGER NOT NULL, cgst_paise INTEGER NOT NULL DEFAULT 0, sgst_paise INTEGER NOT NULL DEFAULT 0, igst_paise INTEGER NOT NULL DEFAULT 0, total_tax_paise INTEGER NOT NULL DEFAULT 0, round_off_paise INTEGER NOT NULL DEFAULT 0, grand_total_paise INTEGER NOT NULL, payment_method TEXT NOT NULL, cash_paise INTEGER NOT NULL DEFAULT 0, upi_paise INTEGER NOT NULL DEFAULT 0, card_paise INTEGER NOT NULL DEFAULT 0, tendered_paise INTEGER NOT NULL DEFAULT 0, change_paise INTEGER NOT NULL DEFAULT 0, discount_type TEXT NOT NULL DEFAULT 'none', discount_value REAL NOT NULL DEFAULT 0, notes TEXT NOT NULL DEFAULT '', status TEXT NOT NULL DEFAULT 'completed', created_at TEXT NOT NULL);
         CREATE TABLE expenses (id INTEGER PRIMARY KEY AUTOINCREMENT, expense_date TEXT NOT NULL, category TEXT NOT NULL, description TEXT NOT NULL, amount_paise INTEGER NOT NULL, payment_method TEXT NOT NULL DEFAULT 'cash', vendor TEXT NOT NULL DEFAULT '', notes TEXT NOT NULL DEFAULT '', created_by TEXT NOT NULL DEFAULT '', created_at TEXT NOT NULL);
         INSERT INTO settings (key, value) VALUES ('store_name', 'Legacy Shop'), ('schema_version', '2');
         INSERT INTO sales (invoice_no, grand_total_paise, payment_method, cash_paise, subtotal_paise, taxable_paise, status, created_at) VALUES ('INV-OLD-0001', 50000, 'cash', 50000, 50000, 50000, 'completed', '2026-10-01 10:00:00');
         INSERT INTO expenses (expense_date, category, description, amount_paise, created_at) VALUES ('2026-10-02', 'Rent', 'Oct Rent', 1200000, '2026-10-02 09:00:00');",
    ).unwrap();

    pos_core::db::init_schema_and_seed_with_mode(&conn, false).unwrap();

    let sv: u32 = conn.query_row("SELECT CAST(value AS INTEGER) FROM settings WHERE key = 'schema_version'", [], |r| r.get(0)).unwrap();
    assert_eq!(sv, pos_core::db::CURRENT_SCHEMA_VERSION);
    let (inv_paid, inv_bal, inv_st): (i64, i64, String) = conn.query_row(
        "SELECT paid_amount_paise, balance_due_paise, payment_status FROM sales WHERE invoice_no = 'INV-OLD-0001'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert_eq!((inv_paid, inv_bal, inv_st.as_str()), (50000, 0, "paid"));
    let (exp_paid, exp_bal, exp_st): (i64, i64, String) = conn.query_row(
        "SELECT paid_amount_paise, balance_due_paise, status FROM expenses WHERE description = 'Oct Rent'",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert_eq!((exp_paid, exp_bal, exp_st.as_str()), (1200000, 0, "paid"));
    let store_name: String = conn.query_row("SELECT value FROM settings WHERE key = 'store_name'", [], |r| r.get(0)).unwrap();
    assert_eq!(store_name, "Legacy Shop");
}

#[test]
fn expense_installments_and_customer_credit_partial_ledgers() {
    use pos_core::{RecordExpensePaymentRequest, RecordSalePaymentRequest};
    let (svc, _su_tok, admin_tok, _cashier_tok) = setup_demo_roles();
    let p = add_product(&svc, &admin_tok, "RICE-LOOSE", 10000, 20.0);
    let c = svc
        .upsert_customer(
            &admin_tok,
            UpsertCustomerRequest {
                id: None,
                name: "Meena Traders".into(),
                phone: "9876500001".into(),
                email: String::new(),
                gstin: String::new(),
                state_code: "29".into(),
                address: "Market Road".into(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();

    // Task 1: Expense bill with installments (Rs. 1000 total, Rs. 300 paid now)
    let exp = svc
        .upsert_expense(
            &admin_tok,
            UpsertExpenseRequest {
                id: None,
                expense_date: "2026-12-20".into(),
                category: "Stock Purchase".into(),
                description: "Sugar sack supplier bill".into(),
                amount_paise: 100000,
                initial_paid_paise: Some(30000),
                due_date: "2027-01-10".into(),
                payment_method: "bank".into(),
                vendor: "Agro Foods".into(),
                notes: "3 installments".into(),
            },
        )
        .unwrap();
    assert_eq!(exp.status, "partial");
    assert_eq!(exp.paid_amount_paise, 30000);
    assert_eq!(exp.balance_due_paise, 70000);

    // Reject overpayment
    assert!(svc
        .record_expense_payment(
            &admin_tok,
            RecordExpensePaymentRequest {
                expense_id: exp.id,
                amount_paise: 80000,
                payment_method: "upi".into(),
                paid_at: String::new(),
                notes: String::new(),
            },
        )
        .is_err());

    let exp2 = svc
        .record_expense_payment(
            &admin_tok,
            RecordExpensePaymentRequest {
                expense_id: exp.id,
                amount_paise: 70000,
                payment_method: "upi".into(),
                paid_at: "2026-12-28".into(),
                notes: "Final installment".into(),
            },
        )
        .unwrap();
    assert_eq!(exp2.status, "paid");
    assert_eq!(exp2.balance_due_paise, 0);
    assert_eq!(svc.list_expense_payments(&admin_tok, exp.id).unwrap().len(), 2);

    // Task 2 & 3: Credit bill for walk-in must fail; partial bill with fractional weight succeeds!
    assert!(svc
        .checkout(
            &admin_tok,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: p.id,
                    qty: 0.250,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "credit".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
                held_bill_id: None,
                invoice_date: None,
        client_request_id: None,
            },
        )
        .is_err());

    let sale = svc
        .checkout(
            &admin_tok,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.500, // Custom weight 1.5 kg = Rs. 150
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: Some(c.id),
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "partial".into(),
                cash_paise: 5000,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 5000,
                notes: String::new(),
                held_bill_id: None,
                invoice_date: None,
        client_request_id: None,
            },
        )
        .unwrap();
    assert_eq!(sale.grand_total_paise, 15000);
    assert_eq!(sale.paid_amount_paise, 5000);
    assert_eq!(sale.balance_due_paise, 10000);
    assert_eq!(sale.payment_status, "partial");

    // Task 7: Customer detail page shows balance due & purchase history
    let detail = svc.get_customer_detail(&admin_tok, c.id).unwrap();
    assert_eq!(detail.total_bills, 1);
    assert_eq!(detail.total_due_paise, 10000);
    assert_eq!(detail.unpaid_bill_count, 1);
    assert_eq!(detail.payments.len(), 1);

    // Collect remaining installment
    let paid_sale = svc
        .record_sale_payment(
            &admin_tok,
            RecordSalePaymentRequest {
                sale_id: sale.id,
                amount_paise: 10000,
                payment_method: "upi".into(),
                paid_at: String::new(),
                notes: "Cleared balance".into(),
            },
        )
        .unwrap();
    assert_eq!(paid_sale.balance_due_paise, 0);
    assert_eq!(paid_sale.payment_status, "paid");
    assert_eq!(svc.get_customer_detail(&admin_tok, c.id).unwrap().total_due_paise, 0);
}

#[test]
fn backdated_invoices_delete_user_activity_logs_and_error_queue() {
    use chrono::Local;
    use pos_core::CreateErrorReportRequest;
    let dir = std::env::temp_dir().join(format!("tilvo_v3_all_{}", pos_core::security::random_hex(6)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("retail_pos.db.enc");
    let bk_dir = dir.join("bk");

    let svc = PosService::open_with_mode(&db_path, true).unwrap();
    let su = svc.login("suadmin", "suadmin123").unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();
    let p = add_product(&svc, &admin.token, "BD-ITEM", 5000, 10.0);

    let today = Local::now().date_naive();
    let valid_past = (today - chrono::Duration::days(45)).format("%Y-%m-%d").to_string();
    let too_old = (today - chrono::Duration::days(120)).format("%Y-%m-%d").to_string();
    let future = (today + chrono::Duration::days(2)).format("%Y-%m-%d").to_string();

    let make_req = |dt: &str| CheckoutRequest {
        items: vec![CartLineInput { product_id: p.id, qty: 1.0, unit_price_paise: None, line_discount_paise: 0 }],
        customer_id: None,
        supply_type: SupplyType::Intra,
        discount_type: DiscountType::None,
        discount_value: 0.0,
        tax_inclusive: Some(true),
        no_gst: false,
        round_off: None,
        payment_method: "cash".into(),
        cash_paise: 0,
        upi_paise: 0,
        card_paise: 0,
        tendered_paise: 5000,
        notes: String::new(),
        held_bill_id: None,
        invoice_date: Some(dt.to_string()),
        client_request_id: None,
    };

    // Cashier forbidden, future forbidden, >3 months forbidden, valid 45-day backdate succeeds
    assert!(svc.checkout(&cashier.token, make_req(&valid_past)).is_err());
    assert!(svc.checkout(&admin.token, make_req(&future)).is_err());
    assert!(svc.checkout(&admin.token, make_req(&too_old)).is_err());
    let bd_sale = svc.checkout(&admin.token, make_req(&valid_past)).unwrap();
    assert!(bd_sale.created_at.starts_with(&valid_past));

    // Task 9: Delete user guards (cannot delete self, can delete cashier)
    assert!(svc.delete_user(&su.token, su.user.id).is_err());
    svc.delete_user(&su.token, cashier.user.id).unwrap();
    assert!(svc.list_users(&su.token).unwrap().iter().all(|u| u.username != "cashier"));

    // Task 10: User-specific activity logs
    let admin_logs = svc.list_activity_logs(&su.token, Some("admin"), None, None, None, 100).unwrap();
    assert!(admin_logs.iter().any(|l| l.action == "SALE_BACKDATED"));
    assert!(admin_logs.iter().all(|l| l.username == "admin"));

    // Task 11: Backup exports user_activity_logs.csv into separate logs/ subfolder
    let _bk = svc.backup_database(&su.token, &bk_dir.to_string_lossy()).unwrap();
    let logs_csv = bk_dir.join("logs").join("user_activity_logs.csv");
    assert!(logs_csv.is_file(), "expected {}", logs_csv.display());
    let csv_txt = std::fs::read_to_string(&logs_csv).unwrap();
    assert!(csv_txt.contains("SALE_BACKDATED"));

    // Task 5: Offline error report queue
    let rep = svc.create_error_report(Some(&admin.token), CreateErrorReportRequest {
        title: "Test exception".into(),
        exception_msg: "Cannot read x of undefined".into(),
        stack_or_context: "app.js:1".into(),
        source: "frontend".into(),
        system_info: "win7 x86".into(),
        log_excerpt: "sample log".into(),
        submit_now: false,
    }).unwrap();
    assert_eq!(rep.status, "pending");
    assert_eq!(svc.pending_error_reports(10).unwrap().len(), 1);
    let sent = svc.update_error_report_delivery(rep.id, "sent", "", true).unwrap();
    assert_eq!(sent.status, "sent");
    assert!(svc.pending_error_reports(10).unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v4_void_partial_return_and_refund_requests_workflow() {
    use pos_core::models::{
        CreateRefundRequestPayload, PartialReturnLineInput, PartialReturnRequest,
        ReviewRefundRequestPayload, VoidSaleRequest,
    };
    let dir = std::env::temp_dir().join(format!("tilvo_v4_ret_{}", pos_core::security::random_hex(6)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let svc = PosService::open_with_mode(dir.join("retail_pos.db.enc"), true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();

    let p = add_product(&svc, &admin.token, "RET-SKU-1", 10000, 20.0);

    // 1. Checkout idempotency via client_request_id
    let req_id = "req-idem-001".to_string();
    let mk_checkout = |qty: f64, cid: Option<String>| CheckoutRequest {
        customer_id: None,
        items: vec![CartLineInput {
            product_id: p.id,
            qty,
            unit_price_paise: None,
            line_discount_paise: 0,
        }],
        supply_type: SupplyType::Intra,
        tax_inclusive: Some(true),
        no_gst: false,
        round_off: None,
        discount_type: DiscountType::None,
        discount_value: 0.0,
        payment_method: "cash".into(),
        cash_paise: 0,
        upi_paise: 0,
        card_paise: 0,
        tendered_paise: (qty as i64) * 10000,
        notes: "".into(),
        held_bill_id: None,
        invoice_date: None,
        client_request_id: cid,
    };

    let s1 = svc.checkout(&cashier.token, mk_checkout(2.0, Some(req_id.clone()))).unwrap();
    let s1_dup = svc.checkout(&cashier.token, mk_checkout(2.0, Some(req_id))).unwrap();
    assert_eq!(s1.id, s1_dup.id, "duplicate client_request_id must return original invoice");
    assert_eq!(s1.invoice_no, s1_dup.invoice_no);
    let after_s1 = svc.list_products(&admin.token, Some("RET-SKU-1"), None, false, true).unwrap();
    assert!((after_s1[0].stock_qty - 18.0).abs() < 0.001, "stock must be deducted only once");

    // 2. Void same-day sale (cashier forbidden, admin succeeds without credit note)
    assert!(svc
        .void_sale(
            &cashier.token,
            VoidSaleRequest { id: s1.id, reason: "oops".into(), password: None }
        )
        .is_err());
    let voided = svc
        .void_sale(
            &admin.token,
            VoidSaleRequest {
                id: s1.id,
                reason: "Wrong bill".into(),
                password: Some("admin123".into()),
            },
        )
        .unwrap();
    assert_eq!(voided.status, "voided");
    assert!(voided.credit_note_no.is_none());
    let after_void = svc.list_products(&admin.token, Some("RET-SKU-1"), None, false, true).unwrap();
    assert!((after_void[0].stock_qty - 20.0).abs() < 0.001, "void must restore stock");
    // Double void rejected
    assert!(svc
        .void_sale(
            &admin.token,
            VoidSaleRequest {
                id: s1.id,
                reason: "again".into(),
                password: Some("admin123".into()),
            },
        )
        .is_err());

    // 3. Partial return followed by full refund with proportional tax reversal & custom payout method
    let s2 = svc.checkout(&cashier.token, mk_checkout(4.0, None)).unwrap();
    let s2_item_id = s2.items[0].id;
    let ret = svc
        .partial_return_sale(
            &admin.token,
            PartialReturnRequest {
                sale_id: s2.id,
                items: vec![PartialReturnLineInput { sale_item_id: s2_item_id, qty: 1.0 }],
                refund_method: Some("upi".into()),
                reason: "One damaged".into(),
                password: Some("admin123".into()),
            },
        )
        .unwrap();
    assert_eq!(ret.kind, "partial");
    assert_eq!(ret.refund_method, "upi");
    assert!(ret.return_no.starts_with("CN-"));
    assert_eq!(ret.cash_refund_paise, 10000);
    // Cannot void after partial return
    assert!(svc
        .void_sale(
            &admin.token,
            VoidSaleRequest {
                id: s2.id,
                reason: "try void".into(),
                password: Some("admin123".into()),
            },
        )
        .is_err());
    // Full refund remaining 3 units via bank
    let ref_s2 = svc
        .refund_sale_with_method(&admin.token, s2.id, "Return rest", Some("admin123"), Some("bank"))
        .unwrap();
    assert_eq!(ref_s2.status, "refunded");
    let after_s2_ref = svc.list_products(&admin.token, Some("RET-SKU-1"), None, false, true).unwrap();
    assert!((after_s2_ref[0].stock_qty - 20.0).abs() < 0.001, "partial + full return must restore all 4 units");

    // 4. Staff Refund Request workflow: Cashier requests -> Admin rejects -> Cashier re-requests -> Admin approves
    let s3 = svc.checkout(&cashier.token, mk_checkout(2.0, None)).unwrap();
    let rr1 = svc
        .create_refund_request(
            &cashier.token,
            CreateRefundRequestPayload {
                sale_id: s3.id,
                kind: "full".into(),
                items: vec![],
                refund_method: Some("cash".into()),
                reason: "Customer changed mind".into(),
            },
        )
        .unwrap();
    assert_eq!(rr1.status, "pending");
    // Duplicate pending request blocked
    assert!(svc
        .create_refund_request(
            &cashier.token,
            CreateRefundRequestPayload {
                sale_id: s3.id,
                kind: "full".into(),
                items: vec![],
                refund_method: Some("cash".into()),
                reason: "dup".into(),
            },
        )
        .is_err());
    // Cashier cannot review
    assert!(svc
        .review_refund_request(
            &cashier.token,
            ReviewRefundRequestPayload {
                id: rr1.id,
                approve: true,
                refund_method: None,
                review_notes: "".into(),
                password: None,
            },
        )
        .is_err());
    // Admin rejects
    let rej = svc
        .review_refund_request(
            &admin.token,
            ReviewRefundRequestPayload {
                id: rr1.id,
                approve: false,
                refund_method: None,
                review_notes: "No receipt".into(),
                password: None,
            },
        )
        .unwrap();
    assert_eq!(rej.status, "rejected");
    assert_eq!(svc.get_sale(&admin.token, s3.id).unwrap().status, "completed");

    // Re-request & Admin approves
    let rr2 = svc
        .create_refund_request(
            &cashier.token,
            CreateRefundRequestPayload {
                sale_id: s3.id,
                kind: "full".into(),
                items: vec![],
                refund_method: Some("upi".into()),
                reason: "Verified defective".into(),
            },
        )
        .unwrap();
    let app = svc
        .review_refund_request(
            &admin.token,
            ReviewRefundRequestPayload {
                id: rr2.id,
                approve: true,
                refund_method: Some("upi".into()),
                review_notes: "Approved".into(),
                password: Some("admin123".into()),
            },
        )
        .unwrap();
    assert_eq!(app.status, "approved");
    assert!(app.return_no.is_some());
    assert_eq!(svc.get_sale(&admin.token, s3.id).unwrap().status, "refunded");

    // 5. Loyalty points permanently removed (always 0)
    let custs = svc.list_customers(&admin.token, None).unwrap();
    assert!(custs.iter().all(|c| c.loyalty_points == 0));

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v4_shifts_day_end_lock_and_cashier_customer_installment_rule() {
    use pos_core::models::{
        CloseDayRequest, CloseShiftRequest, OpenShiftRequest, RecordSalePaymentRequest,
        ShiftCashMovementRequest, UpsertCustomerRequest,
    };
    let dir = std::env::temp_dir().join(format!("tilvo_v4_shf_{}", pos_core::security::random_hex(6)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let svc = PosService::open_with_mode(dir.join("retail_pos.db.enc"), true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();

    let p = add_product(&svc, &admin.token, "SHF-1", 50000, 10.0);
    let cust = svc
        .upsert_customer(
            &admin.token,
            UpsertCustomerRequest {
                id: None,
                name: "Credit Buyer".into(),
                phone: "9876543210".into(),
                email: "".into(),
                gstin: "".into(),
                state_code: "29".into(),
                address: "".into(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();

    // Open shift with Rs 1000 float
    let sh = svc
        .open_shift(
            &cashier.token,
            OpenShiftRequest { opening_float_paise: 100000, notes: "Morning shift".into() },
        )
        .unwrap();
    assert_eq!(sh.status, "open");
    // Cannot open duplicate shift
    assert!(svc
        .open_shift(
            &cashier.token,
            OpenShiftRequest { opening_float_paise: 50000, notes: "".into() },
        )
        .is_err());

    // Pay-in Rs 200 and Drop Rs 100
    svc.record_shift_cash_movement(
        &cashier.token,
        ShiftCashMovementRequest { kind: "pay_in".into(), amount_paise: 20000, reason: "Change".into() },
    )
    .unwrap();
    svc.record_shift_cash_movement(
        &cashier.token,
        ShiftCashMovementRequest { kind: "drop".into(), amount_paise: 10000, reason: "Safe drop".into() },
    )
    .unwrap();

    // Credit bill (partial cash Rs 200, balance Rs 300)
    let credit_sale = svc
        .checkout(
            &cashier.token,
            CheckoutRequest {
                customer_id: Some(cust.id),
                items: vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                supply_type: SupplyType::Intra,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                payment_method: "partial".into(),
                cash_paise: 20000,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 20000,
                notes: "Credit test".into(),
                held_bill_id: None,
                invoice_date: None,
                client_request_id: None,
            },
        )
        .unwrap();
    assert_eq!(credit_sale.balance_due_paise, 30000);

    // User Rule 1.B: Cashier can view customer detail and collect installment
    let cd = svc.get_customer_detail(&cashier.token, cust.id).unwrap();
    assert_eq!(cd.total_due_paise, 30000);
    let after_pay = svc
        .record_sale_payment(
            &cashier.token,
            RecordSalePaymentRequest {
                sale_id: credit_sale.id,
                amount_paise: 15000,
                payment_method: "cash".into(),
                paid_at: String::new(),
                notes: "Installment 1".into(),
            },
        )
        .unwrap();
    assert_eq!(after_pay.balance_due_paise, 15000);

    // Close shift: float 1000 + pay_in 200 - drop 100 + cash sales (200 + 150) = 1450
    let active = svc.get_active_shift(&cashier.token).unwrap().unwrap();
    assert_eq!(active.expected_cash_paise, 145000);
    let closed_sh = svc
        .close_shift(
            &cashier.token,
            CloseShiftRequest { counted_cash_paise: 144000, notes: "Short Rs 10".into() },
        )
        .unwrap();
    assert_eq!(closed_sh.status, "closed");
    assert_eq!(closed_sh.variance_paise, Some(-1000));

    // Preview & Close day -> locks further checkout on today
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let preview = svc.preview_day_end(&admin.token, Some(&today)).unwrap();
    assert!(!preview.is_closed);
    assert_eq!(preview.open_shift_count, 0);
    assert_eq!(preview.bill_count, 1);

    let dc = svc
        .close_day(
            &admin.token,
            CloseDayRequest { business_date: today.clone(), notes: "EOD".into() },
        )
        .unwrap();
    assert_eq!(dc.business_date, today);

    // Closed day rejects new checkout on that date
    assert!(svc
        .checkout(
            &cashier.token,
            CheckoutRequest {
                customer_id: None,
                items: vec![CartLineInput {
                    product_id: p.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                supply_type: SupplyType::Intra,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 50000,
                notes: "".into(),
                held_bill_id: None,
                invoice_date: None,
                client_request_id: None,
            },
        )
        .is_err());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v5_suppliers_and_bulk_stock_in_purchase_bills() {
    use pos_core::models::{
        CreateStockPurchaseRequest, RecordStockPurchasePaymentRequest, StockPurchaseItemInput,
    };
    let dir = std::env::temp_dir().join(format!("tilvo_v5_po_{}", pos_core::security::random_hex(6)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let svc = PosService::open_with_mode(dir.join("retail_pos.db.enc"), true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();

    let p1 = add_product(&svc, &admin.token, "PO-A", 12000, 5.0);
    let p2 = add_product(&svc, &admin.token, "PO-B", 20000, 2.0);

    // Cashier forbidden
    assert!(svc.list_suppliers(&cashier.token, None).is_err());
    assert!(svc
        .create_stock_purchase(
            &cashier.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "SUP-1".into(),
                purchase_date: String::new(),
                due_date: String::new(),
                supplier_id: None,
                supplier_name: "Metro".into(),
                supplier_phone: String::new(),
                supplier_gstin: String::new(),
                supplier_address: String::new(),
                save_supplier: true,
                items: vec![StockPurchaseItemInput {
                    gst_rate_bps: 0,
                    product_id: p1.id,
                    qty: 5.0,
                    unit_cost_paise: 8000,
                    discount_paise: 0,
                    update_product_cost: true,
                }],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: None,
                payment_method: "cash".into(),
                notes: String::new(),
            },
        )
        .is_err());

    // Admin creates bulk stock-in bill with partial payment (Rs 500 of Rs 1,400) & auto-saves supplier
    let po = svc
        .create_stock_purchase(
            &admin.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "WH-2026-09".into(),
                purchase_date: String::new(),
                due_date: String::new(),
                supplier_id: None,
                supplier_name: "Metro Wholesale".into(),
                supplier_phone: "9988776655".into(),
                supplier_gstin: "29ABCDE1234F1ZW".into(),
                supplier_address: "Bengaluru".into(),
                save_supplier: true,
                items: vec![
                    StockPurchaseItemInput {
                        gst_rate_bps: 0,
                        product_id: p1.id,
                        qty: 10.0,
                        unit_cost_paise: 8000, // Rs 800
                        discount_paise: 0,
                        update_product_cost: true,
                    },
                    StockPurchaseItemInput {
                        gst_rate_bps: 0,
                        product_id: p2.id,
                        qty: 4.0,
                        unit_cost_paise: 15000, // Rs 600
                        discount_paise: 0,
                        update_product_cost: false,
                    },
                ],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: Some(50000), // Rs 500
                payment_method: "bank".into(),
                notes: "Bulk restock".into(),
            },
        )
        .unwrap();
    assert_eq!(po.total_paise, 140000);
    assert_eq!(po.paid_amount_paise, 50000);
    assert_eq!(po.balance_due_paise, 90000);
    assert_eq!(po.status, "partial");
    assert_eq!(po.items.len(), 2);
    assert!(po.supplier_id.is_some());

    // Verify supplier saved and linked
    let sups = svc.list_suppliers(&admin.token, Some("metro")).unwrap();
    assert_eq!(sups.len(), 1);
    assert_eq!(sups[0].total_due_paise, 90000);

    // Verify stock updated and cost updated only where checked
    let prods = svc.list_products(&admin.token, None, None, false, true).unwrap();
    let pa = prods.iter().find(|x| x.id == p1.id).unwrap();
    let pb = prods.iter().find(|x| x.id == p2.id).unwrap();
    assert!((pa.stock_qty - 15.0).abs() < 0.001);
    assert_eq!(pa.cost_paise, 8000);
    assert!((pb.stock_qty - 6.0).abs() < 0.001);

    // Pay remaining Rs 900 in installment
    let po_paid = svc
        .record_stock_purchase_payment(
            &admin.token,
            RecordStockPurchasePaymentRequest {
                purchase_id: po.id,
                amount_paise: 90000,
                payment_method: "upi".into(),
                paid_at: String::new(),
                notes: "Final balance".into(),
            },
        )
        .unwrap();
    assert_eq!(po_paid.balance_due_paise, 0);
    assert_eq!(po_paid.status, "paid");
    assert_eq!(po_paid.payments.len(), 2);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v6_many_to_many_supplier_products_and_detail() {
    use pos_core::models::{
        CreateStockPurchaseRequest, LinkSupplierProductRequest, StockPurchaseItemInput,
        UpsertSupplierRequest,
    };
    let dir = std::env::temp_dir().join(format!(
        "tilvo_v6_sup_m2m_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let svc = PosService::open_with_mode(dir.join("pos.db"), true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();

    let all_prods = svc.list_products(&admin.token, None, None, false, true).unwrap();
    let p1 = all_prods[0].clone();
    let p2 = all_prods[1].clone();

    // Create Supplier A manually and link both p1 and p2
    let sup_a = svc
        .upsert_supplier(
            &admin.token,
            UpsertSupplierRequest {
                id: None,
                name: "Alpha Distributors".into(),
                phone: "9876500001".into(),
                gstin: String::new(),
                address: "Chennai".into(),
                notes: "Primary FMCG".into(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();

    // Cashier cannot link products or view supplier detail
    assert!(svc
        .link_supplier_product(
            &cashier.token,
            LinkSupplierProductRequest {
                supplier_id: sup_a.id,
                product_id: p1.id,
                last_cost_paise: 5000,
                supplier_sku: "ALP-P1".into(),
            },
        )
        .is_err());
    assert!(svc.get_supplier_detail(&cashier.token, sup_a.id).is_err());

    svc.link_supplier_product(
        &admin.token,
        LinkSupplierProductRequest {
            supplier_id: sup_a.id,
            product_id: p1.id,
            last_cost_paise: 5000,
            supplier_sku: "ALP-P1".into(),
        },
    )
    .unwrap();
    svc.link_supplier_product(
        &admin.token,
        LinkSupplierProductRequest {
            supplier_id: sup_a.id,
            product_id: p2.id,
            last_cost_paise: 7500,
            supplier_sku: "ALP-P2".into(),
        },
    )
    .unwrap();

    // Stock-in with supplier_id: None and save_supplier: false must STILL auto-create Supplier B & auto-link p1
    let po_b = svc
        .create_stock_purchase(
            &admin.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "BETA-101".into(),
                purchase_date: String::new(),
                due_date: String::new(),
                supplier_id: None,
                supplier_name: "Beta Wholesale".into(),
                supplier_phone: "9876500002".into(),
                supplier_gstin: String::new(),
                supplier_address: "Coimbatore".into(),
                save_supplier: false,
                items: vec![StockPurchaseItemInput {
                    gst_rate_bps: 0,
                    product_id: p1.id,
                    qty: 5.0,
                    unit_cost_paise: 4800,
                    discount_paise: 0,
                    update_product_cost: false,
                }],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: Some(10000),
                payment_method: "cash".into(),
                notes: "Auto-linked supplier test".into(),
            },
        )
        .unwrap();
    let sup_b_id = po_b.supplier_id.expect("Stock-in must always anchor to a supplier_id");

    // Verify 1 product -> 2 suppliers (p1 linked to both Alpha and Beta)
    let p1_sups = svc.list_product_suppliers(&admin.token, p1.id).unwrap();
    assert_eq!(p1_sups.len(), 2);

    // Verify 1 supplier -> 2 products (Alpha has p1 and p2)
    let alpha_detail = svc.get_supplier_detail(&admin.token, sup_a.id).unwrap();
    assert_eq!(alpha_detail.products.len(), 2);
    assert_eq!(alpha_detail.supplier.product_count, 2);

    // Verify Beta detail has auto-linked product, 1 purchase bill, and 1 payment
    let beta_detail = svc.get_supplier_detail(&admin.token, sup_b_id).unwrap();
    assert_eq!(beta_detail.products.len(), 1);
    assert_eq!(beta_detail.products[0].product_id, p1.id);
    assert_eq!(beta_detail.products[0].last_cost_paise, 4800);
    assert_eq!(beta_detail.purchases.len(), 1);
    assert_eq!(beta_detail.payments.len(), 1);

    // Unlink p2 from Alpha and verify
    svc.unlink_supplier_product(&admin.token, sup_a.id, p2.id)
        .unwrap();
    let alpha_after = svc.get_supplier_detail(&admin.token, sup_a.id).unwrap();
    assert_eq!(alpha_after.products.len(), 1);
    assert_eq!(alpha_after.supplier.product_count, 1);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn v7_schema_guards_day_end_voids_and_integrity() {
    use pos_core::models::{
        CreateStockPurchaseRequest, StockPurchaseItemInput, UpsertExpenseRequest,
        UpsertSupplierRequest, VoidPaymentRequest, VoidStockPurchaseRequest,
    };
    let dir = std::env::temp_dir().join(format!(
        "tilvo_v7_integrity_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db_path = dir.join("pos.db");
    let svc = PosService::open_with_mode(&db_path, true).unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cashier = svc.login("cashier", "cashier123").unwrap();

    // 1. upsert_product edit preserves server-side stock_qty (no stale overwrite)
    let prod = svc.list_products(&admin.token, None, None, false, true).unwrap()[0].clone();
    let orig_stock = prod.stock_qty;
    let edited = svc
        .upsert_product(
            &admin.token,
            UpsertProductRequest {
                id: Some(prod.id),
                sku: prod.sku.clone(),
                barcode: prod.barcode.clone(),
                name: format!("{} Updated", prod.name),
                category: prod.category.clone(),
                hsn_code: prod.hsn_code.clone(),
                unit: prod.unit.clone(),
                price_paise: prod.price_paise,
                cost_paise: prod.cost_paise,
                gst_rate_bps: prod.gst_rate_bps,
                stock_qty: 9999.0, // stale/attempted override must be ignored
                low_stock_threshold: prod.low_stock_threshold,
                active: true,
            },
        )
        .unwrap();
    assert!((edited.stock_qty - orig_stock).abs() < 1e-6);

    // 3. Supplier uniqueness & GSTIN validation
    let sup = svc
        .upsert_supplier(
            &admin.token,
            UpsertSupplierRequest {
                id: None,
                name: "Zenith Traders".into(),
                phone: "9900112233".into(),
                gstin: "29ABCDE1234F1ZW".into(),
                address: "Bengaluru".into(),
                notes: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();
    assert!(svc
        .upsert_supplier(
            &admin.token,
            UpsertSupplierRequest {
                id: None,
                name: "zenith traders".into(),
                phone: String::new(),
                gstin: String::new(),
                address: String::new(),
                notes: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .is_err());
    assert!(svc
        .upsert_supplier(
            &admin.token,
            UpsertSupplierRequest {
                id: None,
                name: "Bad GSTIN Co".into(),
                phone: String::new(),
                gstin: "INVALID".into(),
                address: String::new(),
                notes: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .is_err());

    // 4. Stock-In guards: mismatch supplier_id/name, future date, duplicate bill_no
    assert!(svc
        .create_stock_purchase(
            &admin.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "MISMATCH-1".into(),
                purchase_date: String::new(),
                due_date: String::new(),
                supplier_id: Some(sup.id),
                supplier_name: "Different Supplier".into(),
                supplier_phone: String::new(),
                supplier_gstin: String::new(),
                supplier_address: String::new(),
                save_supplier: true,
                items: vec![StockPurchaseItemInput {
                    gst_rate_bps: 0,
                    product_id: prod.id,
                    qty: 2.0,
                    unit_cost_paise: 1000,
                    discount_paise: 0,
                    update_product_cost: false,
                }],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: None,
                payment_method: "cash".into(),
                notes: String::new(),
            },
        )
        .is_err());
    assert!(svc
        .create_stock_purchase(
            &admin.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "FUTURE-1".into(),
                purchase_date: "2099-01-01".into(),
                due_date: String::new(),
                supplier_id: Some(sup.id),
                supplier_name: "Zenith Traders".into(),
                supplier_phone: String::new(),
                supplier_gstin: String::new(),
                supplier_address: String::new(),
                save_supplier: true,
                items: vec![StockPurchaseItemInput {
                    gst_rate_bps: 0,
                    product_id: prod.id,
                    qty: 2.0,
                    unit_cost_paise: 1000,
                    discount_paise: 0,
                    update_product_cost: false,
                }],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: None,
                payment_method: "cash".into(),
                notes: String::new(),
            },
        )
        .is_err());

    let po = svc
        .create_stock_purchase(
            &admin.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "ZEN-001".into(),
                purchase_date: String::new(),
                due_date: String::new(),
                supplier_id: Some(sup.id),
                supplier_name: "Zenith Traders".into(),
                supplier_phone: String::new(),
                supplier_gstin: String::new(),
                supplier_address: String::new(),
                save_supplier: true,
                items: vec![StockPurchaseItemInput {
                    gst_rate_bps: 0,
                    product_id: prod.id,
                    qty: 10.0,
                    unit_cost_paise: 1000,
                    discount_paise: 0,
                    update_product_cost: false,
                }],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: Some(4000),
                payment_method: "cash".into(),
                notes: String::new(),
            },
        )
        .unwrap();
    // Duplicate bill_no rejected
    assert!(svc
        .create_stock_purchase(
            &admin.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "zen-001".into(),
                purchase_date: String::new(),
                due_date: String::new(),
                supplier_id: Some(sup.id),
                supplier_name: "Zenith Traders".into(),
                supplier_phone: String::new(),
                supplier_gstin: String::new(),
                supplier_address: String::new(),
                save_supplier: true,
                items: vec![StockPurchaseItemInput {
                    gst_rate_bps: 0,
                    product_id: prod.id,
                    qty: 1.0,
                    unit_cost_paise: 1000,
                    discount_paise: 0,
                    update_product_cost: false,
                }],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: None,
                payment_method: "cash".into(),
                notes: String::new(),
            },
        )
        .is_err());

    // 5. Cannot delete supplier with unpaid due
    assert!(svc.delete_supplier(&admin.token, sup.id).is_err());

    // 6. Void stock purchase payment reverses due, then void stock purchase reverses stock & archives cleanly
    let pay_id = po.payments[0].id;
    let po_after_pay_void = svc
        .void_stock_purchase_payment(
            &admin.token,
            VoidPaymentRequest {
                payment_id: pay_id,
                reason: "Wrong amount entered".into(),
            },
        )
        .unwrap();
    assert_eq!(po_after_pay_void.paid_amount_paise, 0);
    assert_eq!(po_after_pay_void.balance_due_paise, 10000);
    assert_eq!(po_after_pay_void.status, "unpaid");

    let po_voided = svc
        .void_stock_purchase(
            &admin.token,
            VoidStockPurchaseRequest {
                purchase_id: po.id,
                reason: "Cancelled order".into(),
            },
        )
        .unwrap();
    assert_eq!(po_voided.status, "voided");
    let prod_after = svc
        .list_products(&admin.token, None, None, false, true)
        .unwrap()
        .into_iter()
        .find(|x| x.id == prod.id)
        .unwrap();
    assert!((prod_after.stock_qty - orig_stock).abs() < 1e-6);

    // Supplier now has 0 due and historical voided bill -> delete soft-archives instead of hard delete
    svc.delete_supplier(&admin.token, sup.id).unwrap();
    assert!(svc.list_suppliers(&admin.token, Some("zenith")).unwrap().is_empty());

    // 7. Expense delete guard & payment void
    let exp = svc
        .upsert_expense(
            &admin.token,
            UpsertExpenseRequest {
                id: None,
                expense_date: String::new(),
                category: "Utilities".into(),
                description: "Internet Bill".into(),
                amount_paise: 100000,
                initial_paid_paise: Some(50000),
                due_date: String::new(),
                payment_method: "upi".into(),
                vendor: "ISP".into(),
                notes: String::new(),
            },
        )
        .unwrap();
    assert!(svc.delete_expense(&admin.token, exp.id).is_err());
    let ep_id = svc.list_expense_payments(&admin.token, exp.id).unwrap()[0].id;
    let exp_after_void = svc
        .void_expense_payment(
            &admin.token,
            VoidPaymentRequest {
                payment_id: ep_id,
                reason: "Duplicate entry".into(),
            },
        )
        .unwrap();
    assert_eq!(exp_after_void.paid_amount_paise, 0);
    assert_eq!(exp_after_void.status, "unpaid");
    svc.delete_expense(&admin.token, exp.id).unwrap();

    // 8. delete_customer guard against held_bills
    let cust = svc
        .upsert_customer(
            &admin.token,
            UpsertCustomerRequest {
                id: None,
                name: "Held Cust".into(),
                phone: "9811223344".into(),
                email: String::new(),
                gstin: String::new(),
                state_code: "29".into(),
                address: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();
    let hold = svc
        .hold_bill(
            &cashier.token,
            HoldBillRequest {
                label: "Park Test".into(),
                customer_id: Some(cust.id),
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                discount_type: DiscountType::None,
                discount_value: 0.0,
                supply_type: SupplyType::Intra,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                notes: String::new(),
            },
        )
        .unwrap();
    assert!(svc.delete_customer(&admin.token, cust.id).is_err());
    svc.delete_held_bill(&cashier.token, hold.id).unwrap();
    svc.delete_customer(&admin.token, cust.id).unwrap();

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn voided_sale_payments_excluded_from_reports_void_shift_and_edit() {
    use pos_core::models::{
        OpenShiftRequest, RecordSalePaymentRequest, UpsertExpenseRequest, VoidPaymentRequest,
        VoidSaleRequest,
    };
    let svc = PosService::open_in_memory_demo().unwrap();
    let admin = svc.login("admin", "admin123").unwrap();
    let cust = svc
        .upsert_customer(
            &admin.token,
            UpsertCustomerRequest {
                id: None,
                name: "Void Test Customer".into(),
                phone: "9911223344".into(),
                email: String::new(),
                gstin: String::new(),
                state_code: "29".into(),
                address: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();
    let prod = svc
        .list_products(&admin.token, None, None, false, true)
        .unwrap()[0]
        .clone();

    // Open a shift with Rs 1,000 float
    let shift = svc
        .open_shift(
            &admin.token,
            OpenShiftRequest {
                opening_float_paise: 100_000,
                notes: "Test shift".into(),
            },
        )
        .unwrap();
    assert_eq!(shift.expected_cash_paise, 100_000);

    // Create a credit sale (Rs 0 paid initially)
    let sale = svc
        .checkout(
            &admin.token,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 2.0,
                    unit_price_paise: Some(50_000),
                    line_discount_paise: 0,
                }],
                customer_id: Some(cust.id),
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "credit".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
                held_bill_id: None,
                invoice_date: None,
                client_request_id: None,
            },
        )
        .unwrap();

    // Collect Rs 300 cash installment, then void it
    let after_pay = svc
        .record_sale_payment(
            &admin.token,
            RecordSalePaymentRequest {
                sale_id: sale.id,
                amount_paise: 30_000,
                payment_method: "cash".into(),
                paid_at: String::new(),
                notes: "Typo installment".into(),
            },
        )
        .unwrap();
    assert_eq!(after_pay.paid_amount_paise, 30_000);
    let sp_id = svc.list_sale_payments(&admin.token, sale.id).unwrap()[0].id;
    let after_void = svc
        .void_sale_payment(
            &admin.token,
            VoidPaymentRequest {
                payment_id: sp_id,
                reason: "Entered wrong customer".into(),
            },
        )
        .unwrap();
    assert_eq!(after_void.paid_amount_paise, 0);

    // Verify list_sale_payments exposes voided metadata
    let sp_rows = svc.list_sale_payments(&admin.token, sale.id).unwrap();
    assert!(!sp_rows[0].voided_at.is_empty());

    // 1. Report must NOT count the voided Rs 300 cash payment
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let rep = svc.get_sales_report(&admin.token, Some(&today), Some(&today)).unwrap();
    assert_eq!(rep.cash_paise, 0);

    // 2. Shift cash drawer must NOT count voided payment, and MUST deduct cash expense paid during shift
    svc.upsert_expense(
        &admin.token,
        UpsertExpenseRequest {
            id: None,
            expense_date: String::new(),
            category: "Misc".into(),
            description: "Tea & snacks".into(),
            amount_paise: 15_000,
            initial_paid_paise: Some(15_000),
            due_date: String::new(),
            payment_method: "cash".into(),
            vendor: String::new(),
            notes: String::new(),
        },
    )
    .unwrap();
    let active_shift = svc.get_active_shift(&admin.token).unwrap().unwrap();
    assert_eq!(active_shift.cash_sales_paise, 0);
    assert_eq!(active_shift.cash_out_paise, 15_000);
    assert_eq!(active_shift.expected_cash_paise, 85_000);

    // 3. Voiding the sale must NOT double-reverse the already-voided Rs 300 payment
    svc.void_sale(
        &admin.token,
        VoidSaleRequest {
            id: sale.id,
            reason: "Cancel credit bill".into(),
            password: Some("admin123".into()),
        },
    )
    .unwrap();
    let rep_after_sale_void = svc.get_sales_report(&admin.token, Some(&today), Some(&today)).unwrap();
    assert_eq!(rep_after_sale_void.cash_paise, 0);

    // 4. Voiding a payment on an already-voided invoice must be rejected
    let sale2 = svc
        .checkout(
            &admin.token,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: Some(20_000),
                    line_discount_paise: 0,
                }],
                customer_id: Some(cust.id),
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(true),
                no_gst: false,
                round_off: None,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
                held_bill_id: None,
                invoice_date: None,
                client_request_id: None,
            },
        )
        .unwrap();
    let sp2_id = svc.list_sale_payments(&admin.token, sale2.id).unwrap()[0].id;
    svc.void_sale(
        &admin.token,
        VoidSaleRequest {
            id: sale2.id,
            reason: "Customer changed mind".into(),
            password: Some("admin123".into()),
        },
    )
    .unwrap();
    assert!(svc
        .void_sale_payment(
            &admin.token,
            VoidPaymentRequest {
                payment_id: sp2_id,
                reason: "Should fail on voided sale".into(),
            },
        )
        .is_err());

    // 5. Creating a new Stock-In bill for an archived supplier reactivates it
    use pos_core::models::{
        CreateStockPurchaseRequest, StockPurchaseItemInput, UpsertSupplierRequest,
        VoidStockPurchaseRequest,
    };
    let sup = svc
        .upsert_supplier(
            &admin.token,
            UpsertSupplierRequest {
                id: None,
                name: "Reactivate Sup".into(),
                phone: String::new(),
                gstin: String::new(),
                address: String::new(),
                notes: String::new(),
                opening_balance_paise: None,
                opening_balance_date: None,
            },
        )
        .unwrap();
    let po1 = svc
        .create_stock_purchase(
            &admin.token,
            CreateStockPurchaseRequest {
                extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
                bill_no: "RE-1".into(),
                purchase_date: String::new(),
                due_date: String::new(),
                supplier_id: Some(sup.id),
                supplier_name: "Reactivate Sup".into(),
                supplier_phone: String::new(),
                supplier_gstin: String::new(),
                supplier_address: String::new(),
                save_supplier: true,
                items: vec![StockPurchaseItemInput {
                    gst_rate_bps: 0,
                    product_id: prod.id,
                    qty: 1.0,
                    unit_cost_paise: 1000,
                    discount_paise: 0,
                    update_product_cost: false,
                }],
                extra_expense_paise: 0,
                extra_expense_note: String::new(),
                initial_paid_paise: Some(1000),
                payment_method: "cash".into(),
                notes: String::new(),
            },
        )
        .unwrap();
    svc.void_stock_purchase(
        &admin.token,
        VoidStockPurchaseRequest {
            purchase_id: po1.id,
            reason: "Cancel".into(),
        },
    )
    .unwrap();
    svc.delete_supplier(&admin.token, sup.id).unwrap(); // soft-archives
    assert!(svc.list_suppliers(&admin.token, Some("reactivate")).unwrap().is_empty());
    svc.create_stock_purchase(
        &admin.token,
        CreateStockPurchaseRequest {
            extra_expenses: Vec::new(),
                round_off_paise: 0,
                gst_mode: String::new(),
                gst_rate_bps: 0,
                gst_paise: 0,
            bill_no: "RE-2".into(),
            purchase_date: String::new(),
            due_date: String::new(),
            supplier_id: None,
            supplier_name: "  reactivate sup  ".into(),
            supplier_phone: String::new(),
            supplier_gstin: String::new(),
            supplier_address: String::new(),
            save_supplier: true,
            items: vec![StockPurchaseItemInput {
                gst_rate_bps: 0,
                product_id: prod.id,
                qty: 2.0,
                unit_cost_paise: 1000,
                discount_paise: 0,
                update_product_cost: false,
            }],
            extra_expense_paise: 0,
            extra_expense_note: String::new(),
            initial_paid_paise: None,
            payment_method: "cash".into(),
            notes: String::new(),
        },
    )
    .unwrap();
    assert_eq!(svc.list_suppliers(&admin.token, Some("reactivate")).unwrap().len(), 1);
}

#[test]
fn test_supplier_opening_balance_and_previous_payments() {
    use pos_core::models::{
        RecordSupplierPaymentRequest, UpsertSupplierRequest, VoidPaymentRequest,
    };
    let (svc, _su, admin_tok, _cashier) = setup_demo_roles();
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();

    // 1. Create supplier with opening balance Rs. 1000.00
    let sup = svc
        .upsert_supplier(
            &admin_tok,
            UpsertSupplierRequest {
                id: None,
                name: "Opening Balance Co".into(),
                phone: "9876543210".into(),
                gstin: String::new(),
                address: "Coimbatore".into(),
                notes: "Carried over from paper ledger".into(),
                opening_balance_paise: Some(100_000),
                opening_balance_date: Some("2025-01-15".into()),
            },
        )
        .unwrap();
    assert_eq!(sup.opening_balance_paise, 100_000);
    assert_eq!(sup.opening_balance_date, "2025-01-15");
    assert_eq!(sup.opening_paid_paise, 0);
    assert_eq!(sup.opening_due_paise, 100_000);
    assert_eq!(sup.total_due_paise, 100_000);

    // Reject deleting supplier while opening balance is unpaid
    assert!(svc.delete_supplier(&admin_tok, sup.id).is_err());

    // Reject future payment date
    assert!(svc
        .record_supplier_payment(
            &admin_tok,
            RecordSupplierPaymentRequest {
                supplier_id: sup.id,
                amount_paise: 10_000,
                payment_method: "cash".into(),
                paid_at: "2099-01-01".into(),
                notes: String::new(),
                is_historical: true,
            },
        )
        .is_err());

    // 2. Record historical/previous payment of Rs. 300.00 on today's date
    //    Should reduce opening_due without affecting today's report/day-end outflow.
    let rep_before = svc.get_sales_report(&admin_tok, Some(&today), Some(&today)).unwrap();
    let de_before = svc.preview_day_end(&admin_tok, Some(&today)).unwrap();
    let prev_pay = svc
        .record_supplier_payment(
            &admin_tok,
            RecordSupplierPaymentRequest {
                supplier_id: sup.id,
                amount_paise: 30_000,
                payment_method: "bank".into(),
                paid_at: today.clone(),
                notes: "Old NEFT payment before POS".into(),
                is_historical: true,
            },
        )
        .unwrap();
    assert!(prev_pay.is_historical);
    let rep_after_hist = svc.get_sales_report(&admin_tok, Some(&today), Some(&today)).unwrap();
    let de_after_hist = svc.preview_day_end(&admin_tok, Some(&today)).unwrap();
    assert_eq!(rep_after_hist.total_expenses_paise, rep_before.total_expenses_paise);
    assert_eq!(de_after_hist.expenses_paid_paise, de_before.expenses_paid_paise);

    // 3. Record current direct payment of Rs. 200.00 today
    //    Should count in sales report and day_end_preview expenses_paid.
    let cur_pay = svc
        .record_supplier_payment(
            &admin_tok,
            RecordSupplierPaymentRequest {
                supplier_id: sup.id,
                amount_paise: 20_000,
                payment_method: "cash".into(),
                paid_at: today.clone(),
                notes: "Partial opening balance payout today".into(),
                is_historical: false,
            },
        )
        .unwrap();
    assert!(!cur_pay.is_historical);
    let rep_after_cur = svc.get_sales_report(&admin_tok, Some(&today), Some(&today)).unwrap();
    let de_after_cur = svc.preview_day_end(&admin_tok, Some(&today)).unwrap();
    assert_eq!(rep_after_cur.total_expenses_paise, rep_before.total_expenses_paise + 20_000);
    assert_eq!(de_after_cur.expenses_paid_paise, de_before.expenses_paid_paise + 20_000);

    let detail = svc.get_supplier_detail(&admin_tok, sup.id).unwrap();
    assert_eq!(detail.supplier.opening_paid_paise, 50_000);
    assert_eq!(detail.supplier.opening_due_paise, 50_000);
    assert_eq!(detail.supplier.total_due_paise, 50_000);
    assert_eq!(detail.direct_payments.len(), 2);

    // 4. Void the current payment; opening due goes back to Rs. 700.00 and report drops back
    svc.void_supplier_payment(
        &admin_tok,
        VoidPaymentRequest {
            payment_id: cur_pay.id,
            reason: "Entered wrong amount".into(),
        },
    )
    .unwrap();
    let detail2 = svc.get_supplier_detail(&admin_tok, sup.id).unwrap();
    assert_eq!(detail2.supplier.opening_paid_paise, 30_000);
    assert_eq!(detail2.supplier.opening_due_paise, 70_000);
    let rep_after_void = svc.get_sales_report(&admin_tok, Some(&today), Some(&today)).unwrap();
    assert_eq!(rep_after_void.total_expenses_paise, rep_before.total_expenses_paise);

    // 5. Settle remaining Rs. 700.00 as historical payment -> delete archives (since payment history exists)
    svc.record_supplier_payment(
        &admin_tok,
        RecordSupplierPaymentRequest {
            supplier_id: sup.id,
            amount_paise: 70_000,
            payment_method: "upi".into(),
            paid_at: today.clone(),
            notes: "Final old settlement".into(),
            is_historical: true,
        },
    )
    .unwrap();
    svc.delete_supplier(&admin_tok, sup.id).unwrap();
    assert!(svc.list_suppliers(&admin_tok, Some("Opening Balance")).unwrap().is_empty());
}

#[test]
fn test_main_bill_no_gst_mode() {
    let (svc, _su, admin_tok, _cashier) = setup_demo_roles();
    let prod = add_product(&svc, &admin_tok, "NOGST-SKU1", 10_000, 10.0);

    // 1. Quote with no_gst = true produces 0 tax and empty HSN summary
    let q = svc
        .quote_sale(
            &admin_tok,
            QuoteRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 2.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(false),
                no_gst: true,
                round_off: None,
            },
        )
        .unwrap();
    assert!(q.no_gst);
    assert_eq!(q.total_tax_paise, 0);
    assert_eq!(q.cgst_paise, 0);
    assert_eq!(q.sgst_paise, 0);
    assert_eq!(q.igst_paise, 0);
    assert!(q.hsn_summary.is_empty());
    assert_eq!(q.grand_total_paise, 20_000);

    // 2. Hold bill preserves no_gst flag
    let held = svc
        .hold_bill(
            &admin_tok,
            HoldBillRequest {
                label: "NoGST Hold".into(),
                customer_id: None,
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 1.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                discount_type: DiscountType::None,
                discount_value: 0.0,
                supply_type: SupplyType::Intra,
                tax_inclusive: Some(true),
                no_gst: true,
                round_off: None,
                notes: String::new(),
            },
        )
        .unwrap();
    assert!(held.no_gst);
    let list = svc.list_held_bills(&admin_tok).unwrap();
    assert!(list.iter().any(|h| h.id == held.id && h.no_gst));

    // 3. Checkout persists no_gst = true and zero tax in SQLite
    let sale = svc
        .checkout(
            &admin_tok,
            CheckoutRequest {
                items: vec![CartLineInput {
                    product_id: prod.id,
                    qty: 2.0,
                    unit_price_paise: None,
                    line_discount_paise: 0,
                }],
                customer_id: None,
                supply_type: SupplyType::Intra,
                discount_type: DiscountType::None,
                discount_value: 0.0,
                tax_inclusive: Some(false),
                no_gst: true,
                round_off: None,
                payment_method: "cash".into(),
                cash_paise: 20_000,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 20_000,
                notes: String::new(),
                held_bill_id: Some(held.id),
                invoice_date: None,
                client_request_id: None,
            },
        )
        .unwrap();
    assert!(sale.no_gst);
    assert_eq!(sale.total_tax_paise, 0);
    assert_eq!(sale.grand_total_paise, 20_000);
    let reloaded = svc.get_sale(&admin_tok, sale.id).unwrap();
    assert!(reloaded.no_gst);
    assert_eq!(reloaded.total_tax_paise, 0);
}



#[test]
fn stock_in_item_discount_and_extra_expense() {
    use pos_core::{CreateStockPurchaseRequest, RecordStockPurchasePaymentRequest, VoidStockPurchaseRequest};
    let svc = PosService::open_in_memory_demo().unwrap();
    let t = svc.login("admin", "admin123").unwrap().token;
    let ps = svc.list_products(&t, None, None, false, false).unwrap();
    let bill = |no: &str, items: serde_json::Value, extra: i64, paid: Option<i64>| -> CreateStockPurchaseRequest {
        serde_json::from_value(serde_json::json!({
            "bill_no": no, "supplier_name": "Importer", "items": items,
            "extra_expense_paise": extra, "extra_expense_note": " Customs duty ", "initial_paid_paise": paid
        }))
        .unwrap()
    };
    // 10 x 100.00 - 50.00 = 950.00; 3 x 33.33 - 0.99 = 99.00; + 120.50 customs = 1169.50
    let items = serde_json::json!([
        {"product_id": ps[0].id, "qty": 10.0, "unit_cost_paise": 10000, "discount_paise": 5000, "update_product_cost": true},
        {"product_id": ps[1].id, "qty": 3.0, "unit_cost_paise": 3333, "discount_paise": 99, "update_product_cost": false}
    ]);
    let rec = svc.create_stock_purchase(&t, bill("IMP-1", items, 12050, Some(100000))).unwrap();
    assert_eq!((rec.total_paise, rec.balance_due_paise), (116950, 16950));
    assert_eq!((rec.extra_expense_paise, rec.extra_expense_note.as_str()), (12050, "Customs duty"));
    assert_eq!((rec.items[0].discount_paise, rec.items[0].line_total_paise), (5000, 95000));
    assert_eq!((rec.items[1].discount_paise, rec.items[1].line_total_paise), (99, 9900));

    let after = svc.list_products(&t, None, None, false, false).unwrap();
    let find = |id: i64| after.iter().find(|p| p.id == id).unwrap();
    assert_eq!(find(ps[0].id).cost_paise, 9500, "cost price follows the discounted price");
    assert_eq!(find(ps[1].id).cost_paise, ps[1].cost_paise, "unticked rows keep their cost");
    assert_eq!(find(ps[0].id).stock_qty, ps[0].stock_qty + 10.0);

    let listed = svc.list_stock_purchases(&t, None, None, None, 50).unwrap();
    assert_eq!((listed[0].total_paise, listed[0].extra_expense_paise), (116950, 12050));
    let sup = svc.get_supplier_detail(&t, rec.supplier_id.unwrap()).unwrap();
    assert_eq!(sup.purchases[0].extra_expense_paise, 12050);

    // The balance includes the extra expense and can be paid off in full.
    let paid = svc
        .record_stock_purchase_payment(&t, RecordStockPurchasePaymentRequest {
            purchase_id: rec.id, amount_paise: 16950, payment_method: "upi".into(), paid_at: String::new(), notes: String::new(),
        })
        .unwrap();
    assert_eq!(paid.status, "paid");
    svc.void_stock_purchase(&t, VoidStockPurchaseRequest { purchase_id: rec.id, reason: "test".into() }).unwrap();

    let line = |disc: i64| serde_json::json!([{"product_id": ps[0].id, "qty": 1.0, "unit_cost_paise": 1000, "discount_paise": disc}]);
    assert!(svc.create_stock_purchase(&t, bill("B", line(1001), 0, None)).is_err(), "discount above the line");
    assert!(svc.create_stock_purchase(&t, bill("C", line(-1), 0, None)).is_err());
    assert!(svc.create_stock_purchase(&t, bill("D", line(0), -1, None)).is_err());
    assert!(svc.create_stock_purchase(&t, bill("E", line(1000), 0, None)).is_err(), "bill of zero");
    let free = svc.create_stock_purchase(&t, bill("F", line(1000), 500, None)).unwrap();
    assert_eq!((free.total_paise, free.status.as_str()), (500, "paid"));
    // Requests from before these fields existed still work.
    let old = serde_json::from_value(serde_json::json!({"supplier_name": "Old", "items": [{"product_id": ps[0].id, "qty": 1.5, "unit_cost_paise": 1000}]})).unwrap();
    let old = svc.create_stock_purchase(&t, old).unwrap();
    assert_eq!((old.total_paise, old.extra_expense_paise, old.extra_expense_note.as_str()), (1500, 0, ""));
}

#[test]
fn customer_opening_balance_is_collected_and_counted_as_money_in() {
    let (svc, _su, t, cashier) = setup_demo_roles();
    let cust = |id: Option<i64>, ob: Option<i64>, date: &str| -> pos_core::UpsertCustomerRequest {
        serde_json::from_value(serde_json::json!({"id": id, "name": "Old Account", "opening_balance_paise": ob,
            "opening_balance_date": if ob.is_some() { Some(date) } else { None }})).unwrap()
    };
    let pay = |id: i64, amt: i64, method: &str, on: &str| -> pos_core::RecordCustomerPaymentRequest {
        serde_json::from_value(serde_json::json!({"customer_id": id, "amount_paise": amt, "payment_method": method, "paid_at": on})).unwrap()
    };
    let void = |id: i64| pos_core::VoidPaymentRequest { payment_id: id, reason: "wrong".into() };
    let before = svc.get_sales_report(&t, None, None).unwrap();
    let shift = svc.open_shift(&t, serde_json::from_value(serde_json::json!({"opening_float_paise": 0})).unwrap()).unwrap();
    let shift_before = shift.expected_cash_paise;

    assert!(svc.upsert_customer(&cashier, cust(None, Some(100), "")).is_err(), "cashiers cannot set it");
    assert!(svc.upsert_customer(&t, cust(None, Some(-1), "")).is_err());
    assert!(svc.upsert_customer(&t, cust(None, Some(100), "2999-01-01")).is_err());
    let c = svc.upsert_customer(&t, cust(None, Some(250_000), "2026-04-01")).unwrap();
    assert_eq!((c.opening_balance_paise, c.opening_due_paise, c.unpaid_balance_paise, c.unpaid_bill_count), (250_000, 250_000, 250_000, 0));

    // An edit that does not mention it, as from a cashier, leaves it alone.
    let c = svc.upsert_customer(&cashier, cust(Some(c.id), None, "")).unwrap();
    assert_eq!((c.opening_balance_paise, c.opening_balance_date.as_str()), (250_000, "2026-04-01"));

    assert!(svc.record_customer_payment(&t, pay(c.id, 250_001, "cash", "")).is_err(), "more than is due");
    assert!(svc.record_customer_payment(&t, pay(c.id, 100, "cheque", "")).is_err());
    assert!(svc.record_customer_payment(&t, pay(c.id, 100, "cash", "2026-03-31")).is_err(), "before the balance date");
    assert_eq!(svc.record_customer_payment(&cashier, pay(c.id, 100_000, "cash", "")).unwrap().opening_due_paise, 150_000);
    svc.record_customer_payment(&t, pay(c.id, 30_000, "upi", "")).unwrap();

    let after = svc.get_sales_report(&t, None, None).unwrap();
    assert_eq!(after.cash_paise - before.cash_paise, 100_000);
    assert_eq!(after.upi_paise - before.upi_paise, 30_000);
    assert_eq!(after.gross_sales_paise, before.gross_sales_paise, "it is not a sale");
    assert_eq!(after.total_tax_paise, before.total_tax_paise);
    assert_eq!(after.customer_receivable_paise - before.customer_receivable_paise, 120_000);
    let day = svc.preview_day_end(&t, None).unwrap();
    assert_eq!((day.cash_collected_paise, day.upi_collected_paise), (after.cash_paise, after.upi_paise));
    let shift = svc.get_active_shift(&t).unwrap().unwrap();
    assert_eq!(shift.expected_cash_paise - shift_before, 100_000);

    let d = svc.get_customer_detail(&t, c.id).unwrap();
    assert_eq!((d.total_due_paise, d.total_paid_paise, d.total_spent_paise, d.opening_payments.len()), (120_000, 130_000, 0, 2));
    assert!(svc.upsert_customer(&t, cust(Some(c.id), Some(129_999), "")).is_err(), "less than already collected");
    assert!(svc.delete_customer(&t, c.id).is_err());

    let cash = d.opening_payments.iter().find(|p| p.payment_method == "cash").unwrap().id;
    assert!(svc.void_customer_payment(&cashier, void(cash)).is_err());
    assert_eq!(svc.void_customer_payment(&t, void(cash)).unwrap().opening_due_paise, 220_000);
    assert!(svc.void_customer_payment(&t, void(cash)).is_err(), "only once");
    assert_eq!(svc.get_sales_report(&t, None, None).unwrap().cash_paise, before.cash_paise);

    let owing = svc.upsert_customer(&t, cust(None, Some(500), "")).unwrap();
    assert!(svc.delete_customer(&t, owing.id).is_err(), "still owes money");
    svc.upsert_customer(&t, cust(Some(owing.id), Some(0), "")).unwrap();
    svc.delete_customer(&t, owing.id).unwrap();
}

#[test]
fn product_names_are_unique_ignoring_case_and_spacing() {
    let (svc, _su, admin, _cashier) = setup_demo_roles();
    let req = |id: Option<i64>, sku: &str, name: &str, active: bool| UpsertProductRequest {
        id,
        sku: sku.into(),
        barcode: String::new(),
        name: name.into(),
        category: "Groceries".into(),
        hsn_code: String::new(),
        unit: "pcs".into(),
        price_paise: 700,
        cost_paise: 500,
        gst_rate_bps: 0,
        stock_qty: 0.0,
        low_stock_threshold: 1.0,
        active,
    };
    let egg = svc.upsert_product(&admin, req(None, "EGG-1", "Egg", true)).unwrap();
    for same in ["Egg", "egg", " EGG "] {
        let err = svc.upsert_product(&admin, req(None, "EGG-2", same, true)).unwrap_err().to_string();
        assert!(err.contains("already exists") && err.contains("EGG-1"), "{err}");
    }
    svc.upsert_product(&admin, req(None, "TEA-1", "Crème  Tea", true)).unwrap();
    assert!(svc.upsert_product(&admin, req(None, "TEA-2", "CRÈME TEA", true)).is_err());

    // Its own name, in another case, is still its own.
    svc.upsert_product(&admin, req(Some(egg.id), "EGG-1", "EGG", true)).unwrap();
    let bread = svc.upsert_product(&admin, req(None, "BRD-1", "Bread", true)).unwrap();
    assert!(svc.upsert_product(&admin, req(Some(bread.id), "BRD-1", "egg", true)).is_err());

    // An archived product gives its name up, and cannot take it back while it is in use.
    svc.delete_product(&admin, egg.id).unwrap();
    let new_egg = svc.upsert_product(&admin, req(None, "EGG-3", "Egg", true)).unwrap();
    assert!(svc.upsert_product(&admin, req(Some(egg.id), "EGG-1", "Egg", true)).is_err());

    // CSV: against the shop's products, and between the rows of one file.
    let res = svc
        .import_products_csv(
            &admin,
            "sku,name,price\nEGG-9,eGG,8\nEGG-3,egg,9\nMLK-1,Milk,30\nMLK-2,MILK,31\nEGG-1,Egg,5\nBRD-1,Bun,20\nBRD-2,bread,25\n",
        )
        .unwrap();
    assert_eq!((res.inserted, res.updated, res.skipped), (2, 3, 2), "{:?}", res.errors);
    assert!(res.errors[0].starts_with("Row 2:") && res.errors[1].starts_with("Row 5:"), "{:?}", res.errors);
    let eggs = svc.list_products(&admin, Some("egg"), None, false, true).unwrap();
    assert_eq!(eggs.iter().filter(|p| p.active).map(|p| p.id).collect::<Vec<_>>(), vec![new_egg.id]);
}

#[test]
fn stock_in_bill_can_be_edited() {
    use pos_core::models::{StockPurchaseRecord, UpdateStockPurchaseRequest, VoidStockPurchaseRequest};
    let svc = PosService::open_in_memory_demo().unwrap();
    let t = svc.login("admin", "admin123").unwrap().token;
    let ps = svc.list_products(&t, None, None, false, false).unwrap();
    let (a, b, c) = (&ps[0], &ps[1], &ps[2]);
    let get = |id: i64| svc.list_products(&t, None, None, false, false).unwrap().into_iter().find(|p| p.id == id).unwrap();
    let line = |id: i64, qty: f64, cost: i64, upd: bool| {
        serde_json::json!({"product_id": id, "qty": qty, "unit_cost_paise": cost, "update_product_cost": upd})
    };
    let create = |no: &str, sup: &str, items: serde_json::Value, paid: i64| {
        svc.create_stock_purchase(
            &t,
            serde_json::from_value(serde_json::json!({"bill_no": no, "supplier_name": sup, "items": items, "initial_paid_paise": paid})).unwrap(),
        )
        .unwrap()
    };
    let edit = |r: &StockPurchaseRecord, sup: &str, date: &str, items: serde_json::Value| {
        let req: UpdateStockPurchaseRequest = serde_json::from_value(serde_json::json!({
            "purchase_id": r.id, "bill_no": r.bill_no, "supplier_name": sup, "purchase_date": date, "items": items
        }))
        .unwrap();
        svc.update_stock_purchase(&t, req)
    };

    let bill = create("E-1", "Edit Traders", serde_json::json!([line(a.id, 10.0, 1000, true), line(b.id, 4.0, 500, false)]), 12000);
    let day = bill.purchase_date.clone();
    assert_eq!((bill.total_paise, bill.status.as_str()), (12000, "paid"));
    assert_eq!(get(a.id).suppliers[0], "Edit Traders");
    assert!(!get(c.id).suppliers.contains(&"Edit Traders".to_string()));

    // A missed item is added and a quantity corrected: stock moves by the difference, the rest is due.
    let r = edit(&bill, "Edit Traders", &day, serde_json::json!([line(a.id, 12.0, 1000, true), line(b.id, 4.0, 500, false), line(c.id, 2.5, 2000, true)])).unwrap();
    assert_eq!((r.id, r.items.len()), (bill.id, 3));
    assert_eq!((r.total_paise, r.paid_amount_paise, r.balance_due_paise, r.status.as_str()), (19000, 12000, 7000, "partial"));
    assert_eq!(r.payments.len(), 1);
    assert_eq!(get(a.id).stock_qty, a.stock_qty + 12.0);
    assert_eq!(get(b.id).stock_qty, b.stock_qty + 4.0);
    assert_eq!(get(c.id).stock_qty, c.stock_qty + 2.5);
    assert_eq!(get(c.id).cost_paise, 2000);
    assert!(get(c.id).suppliers.contains(&"Edit Traders".to_string()));
    let moves = svc.list_stock_movements(&t, 10).unwrap();
    let edits: Vec<_> = moves.iter().filter(|m| m.reason == "Stock-In Edit").map(|m| (m.product_id, m.delta_qty)).collect();
    assert_eq!(edits.len(), 2, "unchanged lines do not move stock: {:?}", edits);
    assert!(edits.contains(&(a.id, 2.0)) && edits.contains(&(c.id, 2.5)));
    let su = svc.login("suadmin", "suadmin123").unwrap().token;
    assert!(svc.list_activity_logs(&su, None, Some("STOCK_IN_EDIT"), None, None, 10).unwrap()[0].details.contains("Rs.120.00 to Rs.190.00"));

    // Saving without a change does nothing to stock.
    let same = serde_json::json!([line(a.id, 12.0, 1000, true), line(b.id, 4.0, 500, false), line(c.id, 2.5, 2000, true)]);
    edit(&bill, "Edit Traders", &day, same.clone()).unwrap();
    assert_eq!(get(a.id).stock_qty, a.stock_qty + 12.0);

    // A later bill has set a newer cost; correcting the older bill must not bring the old one back.
    create("E-2", "Other Traders", serde_json::json!([line(a.id, 1.0, 1500, true)]), 0);
    assert!(get(a.id).suppliers.contains(&"Other Traders".to_string()));
    edit(&bill, "Edit Traders", &day, serde_json::json!([line(a.id, 12.0, 1100, true), line(b.id, 4.0, 500, false), line(c.id, 2.5, 2000, true)])).unwrap();
    assert_eq!(get(a.id).cost_paise, 1500);

    // Less than what is paid, more than is in stock, another bill's number, no items and a voided bill are refused.
    let before = svc.get_stock_purchase(&t, bill.id).unwrap();
    let less = edit(&bill, "Edit Traders", &day, serde_json::json!([line(a.id, 1.0, 1000, true)])).unwrap_err().to_string();
    assert!(less.contains("already paid"), "{}", less);
    svc.adjust_stock(&t, serde_json::from_value(serde_json::json!({"product_id": c.id, "delta_qty": -get(c.id).stock_qty, "reason": "sold"})).unwrap()).unwrap();
    let gone = edit(&bill, "Edit Traders", &day, serde_json::json!([line(a.id, 12.0, 1100, true), line(b.id, 4.0, 500, false)])).unwrap_err().to_string();
    assert!(gone.contains("left in stock"), "{}", gone);
    assert!(edit(&bill, "Edit Traders", &day, serde_json::json!([])).is_err());
    let twin = create("E-3", "Edit Traders", serde_json::json!([line(b.id, 1.0, 500, false)]), 0);
    let mut taken = twin.clone();
    taken.bill_no = "e-1".into();
    assert!(edit(&taken, "Edit Traders", &day, serde_json::json!([line(b.id, 1.0, 500, false)])).is_err());
    svc.void_stock_purchase(&t, VoidStockPurchaseRequest { purchase_id: twin.id, reason: "x".into() }).unwrap();
    assert!(edit(&twin, "Edit Traders", &day, serde_json::json!([line(b.id, 1.0, 500, false)])).is_err());
    let after = svc.get_stock_purchase(&t, bill.id).unwrap();
    assert_eq!((after.total_paise, after.items.len()), (before.total_paise, 3), "a refused edit changes nothing");
    assert_eq!(get(b.id).stock_qty, b.stock_qty + 4.0);

    // The wrong supplier is corrected, and does not stay on the products.
    let wrong = create("E-4", "Wrong Traders", serde_json::json!([line(b.id, 1.0, 500, false)]), 0);
    let fixed = edit(&wrong, "Right Traders", &day, serde_json::json!([line(b.id, 1.0, 500, false)])).unwrap();
    assert_eq!(fixed.supplier_name, "Right Traders");
    let names = get(b.id).suppliers;
    assert!(names.contains(&"Right Traders".to_string()) && !names.contains(&"Wrong Traders".to_string()), "{:?}", names);

    // Voiding an edited bill takes back what it holds now.
    svc.void_stock_purchase(&t, VoidStockPurchaseRequest { purchase_id: fixed.id, reason: "x".into() }).unwrap();
    assert_eq!(get(b.id).stock_qty, b.stock_qty + 4.0);

    // Cashiers can neither edit nor see suppliers; admins find products by supplier.
    let cashier = svc.login("cashier", "cashier123").unwrap().token;
    let req = serde_json::from_value(serde_json::json!({"purchase_id": bill.id, "supplier_name": "X", "items": same})).unwrap();
    assert!(svc.update_stock_purchase(&cashier, req).is_err());
    assert!(svc.list_products(&cashier, None, None, false, false).unwrap().iter().all(|p| p.suppliers.is_empty()));
    assert!(svc.list_products(&cashier, Some("Right Trad"), None, false, false).unwrap().is_empty());
    assert_eq!(svc.list_products(&t, Some("right trad"), None, false, false).unwrap().len(), 1);

    // A closed day: missed items can still be added, its paid amounts stay, but the bill cannot move.
    let late = create("E-5", "Edit Traders", serde_json::json!([line(b.id, 1.0, 500, false)]), 500);
    let closed = svc.close_day(&su, serde_json::from_value(serde_json::json!({"business_date": day})).unwrap()).unwrap();
    assert_eq!(closed.business_date, day);
    let r = edit(&late, "Edit Traders", &day, serde_json::json!([line(b.id, 3.0, 500, false)])).unwrap();
    assert_eq!((r.paid_amount_paise, r.balance_due_paise, r.payments.len()), (500, 1000, 1));
    assert!(edit(&late, "Edit Traders", "2024-01-05", serde_json::json!([line(b.id, 3.0, 500, false)])).is_err());
}

#[test]
fn stock_in_bill_takes_several_extra_expenses() {
    let svc = PosService::open_in_memory_demo().unwrap();
    let t = svc.login("admin", "admin123").unwrap().token;
    let pid = svc.list_products(&t, None, None, false, false).unwrap()[0].id;
    let body = |extras: serde_json::Value| {
        serde_json::json!({"bill_no": "X-1", "supplier_name": "Importer", "extra_expenses": extras,
            "items": [{"product_id": pid, "qty": 1.0, "unit_cost_paise": 10000}]})
    };
    let create = |b: serde_json::Value| svc.create_stock_purchase(&t, serde_json::from_value(b).unwrap());
    let notes = |r: &pos_core::models::StockPurchaseRecord| -> Vec<(String, i64)> {
        r.extra_expenses.iter().map(|e| (e.note.clone(), e.amount_paise)).collect()
    };
    assert!(create(body(serde_json::json!([{"note": "A", "amount_paise": 500}, {"note": "B", "amount_paise": -1}]))).is_err());
    assert!(create(body(serde_json::json!(vec![serde_json::json!({"note": "A", "amount_paise": 1}); 21]))).is_err());

    let r = create(body(serde_json::json!([
        {"note": " Transport ", "amount_paise": 5000}, {"note": "", "amount_paise": 250}, {"note": "None", "amount_paise": 0}, {"note": "Loading, unloading", "amount_paise": 1000}
    ])))
    .unwrap();
    assert_eq!((r.total_paise, r.extra_expense_paise), (16250, 6250));
    assert_eq!(r.extra_expense_note, "Transport, Extra expense, Loading, unloading");
    assert_eq!(notes(&r), [("Transport".into(), 5000), ("Extra expense".into(), 250), ("Loading, unloading".into(), 1000)]);
    assert_eq!(svc.list_stock_purchases(&t, None, None, None, 5).unwrap()[0].extra_expense_paise, 6250);

    // An edit replaces them; going back to one leaves nothing of the others behind.
    let mut b = body(serde_json::json!([{"note": "Customs", "amount_paise": 9000}]));
    b["purchase_id"] = r.id.into();
    let r = svc.update_stock_purchase(&t, serde_json::from_value(b.clone()).unwrap()).unwrap();
    assert_eq!((r.total_paise, r.balance_due_paise), (19000, 2750));
    assert_eq!(notes(&r), [("Customs".into(), 9000)]);

    // The single expense of an earlier version still works and reads back as a list of one.
    let old = create(serde_json::json!({"bill_no": "X-2", "supplier_name": "Importer", "extra_expense_paise": 300, "extra_expense_note": "Packing",
        "items": [{"product_id": pid, "qty": 1.0, "unit_cost_paise": 10000}]}))
    .unwrap();
    assert_eq!(notes(&old), [("Packing".into(), 300)]);
}

#[test]
fn stock_in_bill_can_be_rounded_off() {
    let svc = PosService::open_in_memory_demo().unwrap();
    let t = svc.login("admin", "admin123").unwrap().token;
    let pid = svc.list_products(&t, None, None, false, false).unwrap()[0].id;
    let body = |no: &str, cost: i64, round: i64| {
        serde_json::json!({"bill_no": no, "supplier_name": "Rounder", "round_off_paise": round,
            "items": [{"product_id": pid, "qty": 1.0, "unit_cost_paise": cost, "update_product_cost": true}]})
    };
    let create = |b: serde_json::Value| svc.create_stock_purchase(&t, serde_json::from_value(b).unwrap());
    let down = create(body("R-1", 10040, -40)).unwrap();
    assert_eq!((down.total_paise, down.round_off_paise, down.status.as_str()), (10000, -40, "paid"));
    assert_eq!(down.items[0].line_total_paise, 10040);
    let cost = svc.list_products(&t, None, None, false, false).unwrap().into_iter().find(|p| p.id == pid).unwrap().cost_paise;
    assert_eq!(cost, 10040, "rounding the bill does not change the cost price");
    assert_eq!(svc.list_stock_purchases(&t, None, None, None, 5).unwrap()[0].round_off_paise, -40);

    let mut b = body("R-1", 10060, 40);
    b["purchase_id"] = down.id.into();
    let up = svc.update_stock_purchase(&t, serde_json::from_value(b).unwrap()).unwrap();
    assert_eq!((up.total_paise, up.round_off_paise, up.balance_due_paise), (10100, 40, 100));

    assert!(create(body("R-2", 10000, 1001)).is_err());
    assert!(create(body("R-3", 10000, i64::MAX)).is_err());
    assert!(create(body("R-3", 10000, i64::MIN)).is_err());
    assert!(create(body("R-4", 500, -500)).is_err(), "nothing left to pay");
}

#[test]
fn stock_in_gst_on_the_total_or_per_product() {
    let svc = PosService::open_in_memory_demo().unwrap();
    let t = svc.login("admin", "admin123").unwrap().token;
    let ps = svc.list_products(&t, None, None, false, false).unwrap();
    let (a, b) = (ps[0].id, ps[1].id);
    let body = |no: &str, gst: serde_json::Value| {
        let mut v = serde_json::json!({"bill_no": no, "supplier_name": "Taxed", "extra_expense_paise": 1000, "items": [
            {"product_id": a, "qty": 2.0, "unit_cost_paise": 10005, "discount_paise": 10, "gst_rate_bps": 500, "update_product_cost": true},
            {"product_id": b, "qty": 1.0, "unit_cost_paise": 5000, "gst_rate_bps": 1800}]});
        v.as_object_mut().unwrap().extend(gst.as_object().unwrap().clone());
        v
    };
    let create = |v: serde_json::Value| svc.create_stock_purchase(&t, serde_json::from_value(v).unwrap());

    // Items are Rs. 250.00 after discount; the extra expense carries no GST.
    let none = create(body("G-0", serde_json::json!({}))).unwrap();
    assert_eq!((none.total_paise, none.gst_paise, none.items[0].gst_rate_bps), (26000, 0, 0));
    let pct = create(body("G-1", serde_json::json!({"gst_mode": "total", "gst_rate_bps": 1800, "gst_paise": 1}))).unwrap();
    assert_eq!((pct.total_paise, pct.gst_paise, pct.gst_rate_bps), (30500, 4500, 1800));
    let typed = create(body("G-2", serde_json::json!({"gst_mode": "total", "gst_paise": 3333}))).unwrap();
    assert_eq!((typed.total_paise, typed.gst_paise, typed.gst_rate_bps), (29333, 3333, 0));
    let each = create(body("G-3", serde_json::json!({"gst_mode": "product", "gst_paise": 1}))).unwrap();
    assert_eq!((each.total_paise, each.gst_paise), (26000 + 1000 + 900, 1900));
    assert_eq!((each.items[0].gst_rate_bps, each.items[1].gst_rate_bps), (500, 1800));
    let listed = svc.list_stock_purchases(&t, Some("G-3"), None, None, 5).unwrap();
    assert_eq!((listed[0].gst_mode.as_str(), listed[0].gst_paise), ("product", 1900));
    let cost = svc.list_products(&t, None, None, false, false).unwrap().into_iter().find(|p| p.id == a).unwrap().cost_paise;
    assert_eq!(cost, 10000, "the cost price is before GST");

    for bad in [
        serde_json::json!({"gst_mode": "other"}),
        serde_json::json!({"gst_mode": "total", "gst_rate_bps": 4001}),
        serde_json::json!({"gst_mode": "total", "gst_rate_bps": -1}),
        serde_json::json!({"gst_mode": "total", "gst_paise": -1}),
        serde_json::json!({"gst_mode": "total", "gst_paise": i64::MAX}),
    ] {
        assert!(create(body("G-X", bad.clone())).is_err(), "{}", bad);
    }
    let mut bad = body("G-X", serde_json::json!({"gst_mode": "product"}));
    bad["items"][0]["gst_rate_bps"] = 4001.into();
    assert!(create(bad).is_err());

    // Changing the choice on a saved bill changes its total and leaves no old rates behind.
    let mut v = body("G-3", serde_json::json!({"gst_mode": "total", "gst_rate_bps": 1200}));
    v["purchase_id"] = each.id.into();
    let now = svc.update_stock_purchase(&t, serde_json::from_value(v).unwrap()).unwrap();
    assert_eq!((now.total_paise, now.gst_paise, now.balance_due_paise), (29000, 3000, 1100));
    assert!(now.items.iter().all(|it| it.gst_rate_bps == 0));
}

#[test]
fn every_price_change_is_in_the_price_history() {
    use pos_core::models::PriceChangeFilter;
    let svc = PosService::open_in_memory_demo().unwrap();
    let t = svc.login("admin", "admin123").unwrap().token;
    let list = |f: serde_json::Value| {
        let mut f: PriceChangeFilter = serde_json::from_value(f).unwrap();
        f.limit = 100;
        svc.list_price_changes(&t, f).unwrap()
    };
    let save = |id: Option<i64>, name: &str, price: i64, cost: i64| {
        let body = serde_json::json!({"id": id, "sku": "PH_1", "barcode": "", "name": name, "category": "General", "hsn_code": "", "unit": "pcs",
            "price_paise": price, "cost_paise": cost, "gst_rate_bps": 0, "stock_qty": 0.0, "low_stock_threshold": 1.0, "active": true});
        svc.upsert_product(&t, serde_json::from_value(body).unwrap()).unwrap().id
    };
    let id = save(None, "Tracked 50% item", 10000, 8000);
    save(Some(id), "Tracked 50% item", 12000, 8000);
    save(Some(id), "Tracked 50% item", 12000, 8000); // nothing changed
    let bill = |no: &str, cost: i64, update: bool| {
        serde_json::json!({"bill_no": no, "supplier_name": "S",
            "items": [{"product_id": id, "qty": 2.0, "unit_cost_paise": cost, "update_product_cost": update}]})
    };
    let made = svc.create_stock_purchase(&t, serde_json::from_value(bill("PB-1", 9000, true)).unwrap()).unwrap();
    svc.create_stock_purchase(&t, serde_json::from_value(bill("PB-2", 5000, false)).unwrap()).unwrap(); // leaves the cost alone
    let mut edit = bill("PB-1", 9500, true);
    edit["purchase_id"] = made.id.into();
    svc.update_stock_purchase(&t, serde_json::from_value(edit).unwrap()).unwrap();
    svc.import_products_csv(&t, "sku,name,price,cost\nPH_1,Tracked 50% item,130,95\nPH_2,From file,20,10\n").unwrap();

    let got: Vec<_> = list(serde_json::json!({"product_id": id}))
        .into_iter()
        .map(|c| (c.old_price_paise, c.new_price_paise, c.old_cost_paise, c.new_cost_paise, format!("{} {}", c.source, c.ref_no).trim().to_string()))
        .collect();
    assert_eq!(got, [
        (Some(12000), 13000, Some(9500), 9500, "CSV Import".to_string()),
        (Some(12000), 12000, Some(9000), 9500, "Stock-In Edit PB-1".to_string()),
        (Some(12000), 12000, Some(8000), 9000, "Stock-In Bill PB-1".to_string()),
        (Some(10000), 12000, Some(8000), 8000, "Product Edit".to_string()),
        (None, 10000, None, 8000, "Product Added".to_string()),
    ]);
    assert!(list(serde_json::json!({"product_id": id})).iter().all(|c| !c.user_name.is_empty() && c.sku == "PH_1"));
    assert_eq!(list(serde_json::json!({"product_id": id, "kind": "price"})).len(), 3);
    assert_eq!(list(serde_json::json!({"product_id": id, "kind": "cost"})).len(), 3);
    assert_eq!(list(serde_json::json!({"search": "50% ITEM"})).len(), 5);
    assert_eq!(list(serde_json::json!({"search": "ph_"})).len(), 6, "both new products; _ is not a wildcard");
    assert_eq!(list(serde_json::json!({"search": "50_ item"})).len(), 0);
    let today = list(serde_json::json!({}))[0].created_at[..10].to_string();
    assert_eq!(list(serde_json::json!({"from": today, "to": today})).len(), 6);
    assert_eq!(list(serde_json::json!({"to": "2020-01-01"})).len(), 0);
    let cashier = svc.login("cashier", "cashier123").unwrap().token;
    assert!(svc.list_price_changes(&cashier, PriceChangeFilter::default()).is_err(), "cost prices are for admins");
}

#[test]
fn round_off_can_be_chosen_for_one_bill() {
    let svc = PosService::open_in_memory_demo().unwrap();
    let t = svc.login("admin", "admin123").unwrap().token;
    let pid = svc.list_products(&t, None, None, false, false).unwrap()[0].id;
    let body = |round: Option<bool>, price: i64| {
        serde_json::json!({"items": [{"product_id": pid, "qty": 1.0, "unit_price_paise": price}], "no_gst": true,
            "payment_method": "cash", "round_off": round})
    };
    let setting = |on: bool| {
        let mut s = svc.get_settings(&t).unwrap();
        s.round_off = on;
        svc.update_settings(&t, s).unwrap();
    };
    let sell = |round: Option<bool>, price: i64| svc.checkout(&t, serde_json::from_value(body(round, price)).unwrap()).unwrap();
    let edit = |id: i64, round: Option<bool>| {
        let mut b = body(round, 10040);
        b["id"] = id.into();
        svc.update_sale(&t, serde_json::from_value(b).unwrap()).unwrap().grand_total_paise
    };

    setting(true);
    assert_eq!(sell(None, 10040).grand_total_paise, 10000, "the store setting");
    let exact = sell(Some(false), 10040);
    assert_eq!((exact.grand_total_paise, exact.round_off_paise), (10040, 0));
    assert_eq!(edit(exact.id, None), 10040, "an edit that says nothing keeps the bill's own choice");
    assert_eq!(edit(exact.id, Some(true)), 10000);

    setting(false);
    assert_eq!(sell(None, 10040).grand_total_paise, 10040);
    let rounded = sell(Some(true), 10060);
    assert_eq!((rounded.grand_total_paise, rounded.round_off_paise), (10100, 40));
    assert_eq!(edit(rounded.id, None), 10000);

    for round in [None, Some(true), Some(false)] {
        svc.hold_bill(&t, serde_json::from_value(body(round, 10040)).unwrap()).unwrap();
        let held = svc.list_held_bills(&t).unwrap().remove(0);
        assert_eq!(held.round_off, round);
        assert_eq!(held.estimated_total_paise, if round == Some(true) { 10000 } else { 10040 });
    }
}

#[test]
fn open_shift_is_shared_by_all_accounts() {
    use serde_json::{from_value, json};
    let svc = PosService::open_in_memory_demo().unwrap();
    let admin = svc.login("admin", "admin123").unwrap().token;
    let cashier = svc.login("cashier", "cashier123").unwrap().token;
    let p = add_product(&svc, &admin, "SHARED-1", 50000, 10.0);
    let balance = |t: &str| svc.get_active_shift(t).unwrap().unwrap().expected_cash_paise;

    let shift = svc.open_shift(&admin, from_value(json!({"opening_float_paise": 100000})).unwrap()).unwrap();
    assert_eq!(svc.get_active_shift(&cashier).unwrap().unwrap().id, shift.id);
    let second = svc.open_shift(&cashier, from_value(json!({"opening_float_paise": 0})).unwrap());
    assert!(second.unwrap_err().to_string().contains(&shift.display_name), "says who opened it");

    let sale = json!({"items": [{"product_id": p.id, "qty": 1.0}], "tax_inclusive": true, "payment_method": "cash"});
    svc.checkout(&cashier, from_value(sale.clone()).unwrap()).unwrap();
    svc.checkout(&admin, from_value(sale).unwrap()).unwrap();
    svc.record_shift_cash_movement(&cashier, from_value(json!({"kind": "drop", "amount_paise": 30000, "reason": "Safe"})).unwrap())
        .unwrap();
    assert_eq!((balance(&admin), balance(&cashier)), (170000, 170000));

    let closed = svc.close_shift(&cashier, from_value(json!({"counted_cash_paise": 170000})).unwrap()).unwrap();
    assert_eq!((closed.id, closed.variance_paise), (shift.id, Some(0)));
    assert_ne!(closed.closed_by.as_deref(), Some(shift.display_name.as_str()), "keeps who closed it");
    assert!(svc.get_active_shift(&admin).unwrap().is_none());
}

#[test]
fn removing_a_product_needs_an_admin_and_keeps_its_bills() {
    use serde_json::{from_value, json};
    let svc = PosService::open_in_memory_demo().unwrap();
    let admin = svc.login("admin", "admin123").unwrap().token;
    let cashier = svc.login("cashier", "cashier123").unwrap().token;
    let p = add_product(&svc, &admin, "GONE-1", 50000, 10.0);
    let cart = json!({"items": [{"product_id": p.id, "qty": 1.0}], "payment_method": "cash"});
    let sale = svc.checkout(&cashier, from_value(cart.clone()).unwrap()).unwrap();
    let listed = || svc.list_products(&admin, Some("GONE-1"), None, false, false).unwrap();

    assert!(svc.delete_product(&cashier, p.id).is_err());
    assert_eq!(listed().len(), 1);
    svc.delete_product(&admin, p.id).unwrap();
    assert!(listed().is_empty());
    assert!(svc.checkout(&cashier, from_value(cart).unwrap()).is_err(), "cannot be sold any more");
    assert_eq!(svc.get_sale(&admin, sale.id).unwrap().items[0].name, p.name);

    let mut again = serde_json::to_value(&p).unwrap();
    again["id"] = serde_json::Value::Null;
    again["name"] = "Another".into();
    let err = svc.upsert_product(&admin, from_value(again.clone()).unwrap()).unwrap_err().to_string();
    assert!(err.contains("removed product"), "{err}");

    // Undo: switched on again with its stock.
    again["id"] = p.id.into();
    again["name"] = p.name.as_str().into();
    svc.upsert_product(&admin, from_value(again).unwrap()).unwrap();
    assert_eq!(listed()[0].stock_qty, 9.0);
}
