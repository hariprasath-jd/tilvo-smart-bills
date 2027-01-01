//! Money and access gaps found in the business and security review. Each test failed before its fix.
use pos_core::*;

fn shop() -> (PosService, String, String, String) {
    let svc = PosService::open_in_memory_demo().unwrap();
    let su = svc.login("suadmin", "suadmin123").unwrap().token;
    let admin = svc.login("admin", "admin123").unwrap().token;
    let cashier = svc.login("cashier", "cashier123").unwrap().token;
    (svc, su, admin, cashier)
}

fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// `price` includes GST, so a bill of one unit totals exactly `price`.
fn product(svc: &PosService, admin: &str, sku: &str, price: i64, gst_bps: i32) -> Product {
    svc.upsert_product(
        admin,
        UpsertProductRequest {
            id: None,
            sku: sku.into(),
            barcode: String::new(),
            name: format!("Item {}", sku),
            category: "Test".into(),
            hsn_code: "9999".into(),
            unit: "pcs".into(),
            price_paise: price,
            cost_paise: price / 2,
            gst_rate_bps: gst_bps,
            stock_qty: 100.0,
            low_stock_threshold: 1.0,
            active: true,
        },
    )
    .unwrap()
}

fn customer(svc: &PosService, admin: &str) -> i64 {
    svc.upsert_customer(
        admin,
        UpsertCustomerRequest {
            id: None,
            name: "Gap Customer".into(),
            phone: "9900000001".into(),
            email: String::new(),
            gstin: String::new(),
            state_code: String::new(),
            address: String::new(),
            opening_balance_paise: None,
            opening_balance_date: None,
        },
    )
    .unwrap()
    .id
}

fn bill(p: &Product, qty: f64, method: &str) -> CheckoutRequest {
    CheckoutRequest {
        items: vec![CartLineInput { product_id: p.id, qty, unit_price_paise: None, line_discount_paise: 0 }],
        customer_id: None,
        supply_type: SupplyType::Intra,
        discount_type: DiscountType::None,
        discount_value: 0.0,
        tax_inclusive: Some(true),
        no_gst: false,
        round_off: None,
        payment_method: method.into(),
        cash_paise: 0,
        upi_paise: 0,
        card_paise: 0,
        tendered_paise: 0,
        notes: String::new(),
        held_bill_id: None,
        invoice_date: None,
        client_request_id: None,
    }
}

fn edit(sale: &SaleRecord, p: &Product, qty: f64, method: &str) -> UpdateSaleRequest {
    UpdateSaleRequest {
        id: sale.id,
        items: vec![CartLineInput { product_id: p.id, qty, unit_price_paise: None, line_discount_paise: 0 }],
        customer_id: None,
        supply_type: SupplyType::Intra,
        discount_type: DiscountType::None,
        discount_value: 0.0,
        tax_inclusive: Some(true),
        no_gst: false,
        round_off: None,
        payment_method: method.into(),
        cash_paise: 0,
        upi_paise: 0,
        card_paise: 0,
        tendered_paise: 0,
        notes: String::new(),
    }
}

fn give_back(svc: &PosService, admin: &str, sale: &SaleRecord, qty: f64) -> SaleReturnRecord {
    svc.partial_return_sale(
        admin,
        PartialReturnRequest {
            sale_id: sale.id,
            items: vec![PartialReturnLineInput { sale_item_id: sale.items[0].id, qty }],
            refund_method: Some("cash".into()),
            reason: "Returned".into(),
            password: Some("admin123".into()),
        },
    )
    .unwrap()
}

#[test]
fn day_end_net_sales_subtracts_a_refund_once() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A1", 11_800, 1800);
    svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap();
    let back = svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap();
    svc.refund_sale(&admin, back.id, "Returned", Some("admin123")).unwrap();

    let z = svc.preview_day_end(&admin, None).unwrap();
    assert_eq!(z.gross_sales_paise, 23_600);
    assert_eq!(z.net_sales_paise, 11_800, "one bill of Rs. 118 was really sold");
    assert_eq!(z.total_tax_paise, 1_800);
}

#[test]
fn sales_report_takes_returns_off_gst_once() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A2", 11_800, 1800);
    let part = svc.checkout(&admin, bill(&p, 3.0, "cash")).unwrap();
    give_back(&svc, &admin, &part, 1.0);
    let whole = svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap();
    svc.refund_sale(&admin, whole.id, "Returned", Some("admin123")).unwrap();

    let r = svc.get_sales_report(&admin, None, None).unwrap();
    assert_eq!(r.gross_sales_paise, 47_200);
    assert_eq!(r.returns_total_paise, 23_600);
    assert_eq!(r.total_tax_paise, 3_600, "GST is owed on the 2 units that stayed sold");
    assert_eq!(r.taxable_paise, 20_000);
    assert_eq!(r.gst_slabs.iter().map(|s| s.total_tax_paise).sum::<i64>(), 3_600);
    assert_eq!(r.hsn_summary.iter().find(|h| h.hsn_code == "9999").unwrap().total_qty, 2.0);
    assert_eq!(r.top_products.iter().find(|t| t.sku == "A2").unwrap().qty_sold, 2.0);
}

#[test]
fn refunding_an_old_bill_leaves_its_month_as_filed() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A3", 11_800, 1800);
    let day = (chrono::Local::now().date_naive() - chrono::Duration::days(40)).format("%Y-%m-%d").to_string();
    let mut old = bill(&p, 1.0, "cash");
    old.invoice_date = Some(day.clone());
    let old = svc.checkout(&admin, old).unwrap();
    let before = svc.get_sales_report(&admin, Some(&day), Some(&day)).unwrap();
    svc.refund_sale(&admin, old.id, "Returned", Some("admin123")).unwrap();

    let after = svc.get_sales_report(&admin, Some(&day), Some(&day)).unwrap();
    assert_eq!(after.gross_sales_paise, before.gross_sales_paise);
    assert_eq!(after.total_tax_paise, 1_800);
    let now = svc.get_sales_report(&admin, None, None).unwrap();
    assert_eq!(now.total_tax_paise, -1_800, "the credit note counts on the day it was given");
}

#[test]
fn cash_paid_to_a_supplier_leaves_the_drawer() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A4", 10_000, 0);
    svc.open_shift(&admin, OpenShiftRequest { opening_float_paise: 1_000_000, notes: String::new() }).unwrap();
    let po = svc
        .create_stock_purchase(
            &admin,
            serde_json::from_value(serde_json::json!({
                "bill_no": "S-1", "supplier_name": "Gap Supplier", "initial_paid_paise": 20_000, "payment_method": "cash",
                "items": [{ "product_id": p.id, "qty": 10.0, "unit_cost_paise": 5_000 }],
            }))
            .unwrap(),
        )
        .unwrap();
    svc.record_stock_purchase_payment(
        &admin,
        RecordStockPurchasePaymentRequest {
            purchase_id: po.id,
            amount_paise: 5_000,
            payment_method: "cash".into(),
            paid_at: String::new(),
            notes: String::new(),
        },
    )
    .unwrap();
    let s = svc.get_active_shift(&admin).unwrap().unwrap();
    assert_eq!(s.expected_cash_paise, 1_000_000 - 25_000);
}

#[test]
fn editing_a_bill_does_not_move_its_cash_into_a_later_shift() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A5", 10_000, 0);
    let sale = svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(1100));
    svc.open_shift(&admin, OpenShiftRequest { opening_float_paise: 0, notes: String::new() }).unwrap();
    svc.update_sale(&admin, edit(&sale, &p, 1.0, "cash")).unwrap();
    assert_eq!(svc.get_active_shift(&admin).unwrap().unwrap().expected_cash_paise, 0);
    // Only the extra money taken now belongs to this shift.
    let more = svc.update_sale(&admin, edit(&sale, &p, 3.0, "cash")).unwrap();
    assert_eq!(more.paid_amount_paise, 30_000);
    assert_eq!(svc.get_active_shift(&admin).unwrap().unwrap().expected_cash_paise, 20_000);
    // Lower again: payments must add up to the bill.
    svc.update_sale(&admin, edit(&sale, &p, 2.0, "upi")).unwrap();
    let pays = svc.list_sale_payments(&admin, sale.id).unwrap();
    assert_eq!(pays.iter().map(|x| (x.payment_method.as_str(), x.amount_paise)).collect::<Vec<_>>(), vec![("upi", 20_000)]);
}

#[test]
fn voiding_a_payment_after_a_return_keeps_the_return() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A6", 10_000, 0);
    let mut credit = bill(&p, 10.0, "credit");
    credit.customer_id = Some(customer(&svc, &admin));
    let sale = svc.checkout(&admin, credit).unwrap();
    svc.record_sale_payment(
        &admin,
        RecordSalePaymentRequest {
            sale_id: sale.id,
            amount_paise: 60_000,
            payment_method: "upi".into(),
            paid_at: String::new(),
            notes: String::new(),
        },
    )
    .unwrap();
    give_back(&svc, &admin, &sale, 4.0);
    let pay = svc.list_sale_payments(&admin, sale.id).unwrap()[0].id;
    let after = svc
        .void_sale_payment(&admin, VoidPaymentRequest { payment_id: pay, reason: "Bounced".into() })
        .unwrap();
    assert_eq!(after.balance_due_paise, 60_000, "6 of 10 units are still with the customer");
}

#[test]
fn repurchase_of_a_no_gst_bill_stays_no_gst() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A7", 10_000, 1800);
    let mut req = bill(&p, 1.0, "cash");
    req.no_gst = true;
    let sale = svc.checkout(&admin, req).unwrap();
    svc.refund_sale(&admin, sale.id, "Returned", Some("admin123")).unwrap();
    let again = svc
        .repurchase_sale(
            &admin,
            RepurchaseSaleRequest {
                id: sale.id,
                payment_method: "cash".into(),
                cash_paise: 0,
                upi_paise: 0,
                card_paise: 0,
                tendered_paise: 0,
                notes: String::new(),
            },
        )
        .unwrap();
    assert!(again.no_gst);
}

#[test]
fn bill_numbers_never_pass_16_characters() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A8", 10_000, 0);
    let mut s = svc.get_settings(&admin).unwrap();
    s.invoice_prefix = "ABCDEFG".into();
    svc.update_settings(&admin, s).unwrap();
    let a = svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap().invoice_no;
    let b = svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap().invoice_no;
    assert!(a.len() <= 16 && b.len() <= 16, "{} {}", a, b);
    assert!(a.ends_with("0001") && b.ends_with("0002"));
}

#[test]
fn goods_taxed_at_40_percent_can_be_billed() {
    let (svc, _, admin, _) = shop();
    let p = product(&svc, &admin, "A9", 14_000, 4000);
    let sale = svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap();
    assert_eq!(sale.total_tax_paise, 4_000);
}
#[test]
fn cashiers_cannot_backdate_money_they_collect() {
    let (svc, _, admin, cashier) = shop();
    let p = product(&svc, &admin, "B1", 10_000, 0);
    let mut credit = bill(&p, 1.0, "credit");
    credit.customer_id = Some(customer(&svc, &admin));
    let yesterday = (chrono::Local::now().date_naive() - chrono::Duration::days(1)).format("%Y-%m-%d").to_string();
    credit.invoice_date = Some(yesterday.clone());
    let sale = svc.checkout(&admin, credit).unwrap();
    let pay = |day: &str| RecordSalePaymentRequest {
        sale_id: sale.id,
        amount_paise: 5_000,
        payment_method: "cash".into(),
        paid_at: day.into(),
        notes: String::new(),
    };
    assert!(svc.record_sale_payment(&cashier, pay(&yesterday)).is_err());
    svc.record_sale_payment(&cashier, pay(&today())).unwrap();
    svc.record_sale_payment(&admin, pay(&yesterday)).unwrap();
}

#[test]
fn a_mistyped_gstin_is_refused_but_an_old_one_never_blocks_an_edit() {
    let (svc, _, admin, _) = shop();
    let mut req = UpsertCustomerRequest {
        id: None,
        name: "B2B Buyer".into(),
        phone: "9900000002".into(),
        email: String::new(),
        gstin: "27AAPFU0939F1ZX".into(),
        state_code: String::new(),
        address: String::new(),
        opening_balance_paise: None,
        opening_balance_date: None,
    };
    assert!(svc.upsert_customer(&admin, req.clone()).is_err(), "last letter is wrong");
    req.gstin = "27AAPFU0939F1ZV".into();
    svc.upsert_customer(&admin, req.clone()).unwrap();
    // A UN body's number has its own shape.
    req.name = "Embassy".into();
    req.phone = "9900000003".into();
    req.gstin = "0717USA12345NF1".into();
    svc.upsert_customer(&admin, req).unwrap();
    // The demo customers were stored with numbers that fail the check.
    let old = svc.list_customers(&admin, None).unwrap().into_iter().find(|c| c.gstin == "29AADCS1234K1Z2").unwrap();
    svc.upsert_customer(
        &admin,
        serde_json::from_value(serde_json::json!({ "id": old.id, "name": old.name, "phone": "9811111111", "gstin": old.gstin })).unwrap(),
    )
    .unwrap();
}

#[test]
fn the_owner_can_limit_cashier_discounts_and_gst_changes() {
    let (svc, _, admin, cashier) = shop();
    let p = product(&svc, &admin, "C1", 10_000, 1800);
    let with = |percent: f64, no_gst: bool| {
        let mut b = bill(&p, 1.0, "cash");
        b.discount_type = DiscountType::Percent;
        b.discount_value = percent;
        b.no_gst = no_gst;
        b
    };
    // As before until the owner sets a limit.
    svc.checkout(&cashier, with(50.0, true)).unwrap();

    let mut s = svc.get_settings(&admin).unwrap();
    s.cashier_max_discount_percent = 10.0;
    s.cashier_can_change_gst = false;
    svc.update_settings(&admin, s).unwrap();
    assert!(svc.checkout(&cashier, with(11.0, false)).is_err());
    assert!(svc.checkout(&cashier, with(0.0, true)).is_err());
    let mut line = with(0.0, false);
    line.items[0].line_discount_paise = 2_000;
    assert!(svc.checkout(&cashier, line).is_err(), "an item discount counts too");
    let mut outside = with(0.0, false);
    outside.tax_inclusive = Some(false);
    assert!(svc.checkout(&cashier, outside).is_err());
    let ok = svc.checkout(&cashier, with(10.0, false)).unwrap();
    let mut change = edit(&ok, &p, 1.0, "cash");
    change.discount_type = DiscountType::Percent;
    change.discount_value = 40.0;
    assert!(svc.update_sale(&cashier, change).is_err(), "nor by editing the bill afterwards");
    svc.checkout(&admin, with(50.0, true)).unwrap();
}

#[test]
fn the_activity_log_shows_what_a_change_replaced() {
    let (svc, su, admin, cashier) = shop();
    let p = product(&svc, &admin, "C2", 10_000, 0);
    let sale = svc.checkout(&cashier, bill(&p, 3.0, "cash")).unwrap();
    svc.update_sale(&cashier, edit(&sale, &p, 1.0, "cash")).unwrap();
    svc.upsert_product(
        &admin,
        serde_json::from_value(serde_json::json!({
            "id": p.id, "sku": p.sku, "name": p.name, "category": p.category, "price_paise": 7_500, "cost_paise": 5_000
        }))
        .unwrap(),
    )
    .unwrap();
    let held = svc
        .hold_bill(
            &cashier,
            serde_json::from_value(serde_json::json!({ "label": "Table 4", "items": [{ "product_id": p.id, "qty": 1.0 }] })).unwrap(),
        )
        .unwrap();
    svc.delete_held_bill(&cashier, held.id).unwrap();

    let log = serde_json::to_string(&svc.list_activity_logs(&su, None, None, None, None, 500).unwrap()).unwrap();
    assert!(log.contains("Rs.300.00 -> Rs.100.00"), "bill edit");
    assert!(log.contains("price=Rs.100.00 -> Rs.75.00"), "price edit");
    assert!(log.contains("Discarded held bill"), "held bill");
}

#[test]
fn everyone_can_change_their_own_password_and_wrong_tries_must_wait() {
    let (svc, _, admin, cashier) = shop();
    let other = svc.login("cashier", "cashier123").unwrap().token;
    assert!(svc.change_my_password(&cashier, "nope", "newpass99").is_err());
    assert!(svc.change_my_password(&cashier, "cashier123", "short").is_err());
    svc.change_my_password(&cashier, "cashier123", "newpass99").unwrap();
    assert!(svc.login("cashier", "cashier123").is_err());
    svc.login("cashier", "newpass99").unwrap();
    assert!(svc.get_settings(&cashier).is_ok(), "this sign-in goes on");
    assert!(svc.get_settings(&other).is_err(), "other sign-ins end");

    let p = product(&svc, &admin, "C3", 10_000, 0);
    let sale = svc.checkout(&admin, bill(&p, 1.0, "cash")).unwrap();
    for _ in 0..5 {
        assert!(svc.refund_sale(&admin, sale.id, "x", Some("wrong-one")).is_err());
    }
    let err = svc.refund_sale(&admin, sale.id, "x", Some("admin123")).unwrap_err().to_string();
    assert!(err.contains("Please wait"), "{}", err);
}

#[test]
fn a_partial_return_request_is_paid_out_once() {
    let (svc, _, admin, cashier) = shop();
    let p = product(&svc, &admin, "C4", 10_000, 0);
    let sale = svc.checkout(&cashier, bill(&p, 5.0, "cash")).unwrap();
    let req = svc
        .create_refund_request(
            &cashier,
            serde_json::from_value(serde_json::json!({
                "sale_id": sale.id, "kind": "partial", "reason": "Broken",
                "items": [{ "sale_item_id": sale.items[0].id, "qty": 1.0 }]
            }))
            .unwrap(),
        )
        .unwrap();
    let review = || {
        svc.review_refund_request(
            &admin,
            serde_json::from_value(serde_json::json!({ "id": req.id, "approve": true, "password": "admin123" })).unwrap(),
        )
        .is_ok()
    };
    let paid = std::thread::scope(|s| {
        let all: Vec<_> = (0..4).map(|_| s.spawn(review)).collect();
        all.into_iter().map(|h| h.join().unwrap()).filter(|ok| *ok).count()
    });
    assert_eq!(paid, 1);
    assert_eq!(svc.get_sale(&admin, sale.id).unwrap().items[0].returned_qty, 1.0);
}

fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("tilvo_gap_{}_{}", name, std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Each folder has its own key file, so two folders behave like two computers.
fn new_shop(dir: &std::path::Path, backup_password: &str) -> (PosService, String) {
    let svc = PosService::open_with_mode(dir.join("shop.db"), false).unwrap();
    let owner = svc
        .setup_store(
            serde_json::from_value(serde_json::json!({
                "store_name": "Old PC Shop", "admin_username": "owner", "admin_display_name": "Owner",
                "admin_password": "ownerpass1", "backup_password": backup_password
            }))
            .unwrap(),
        )
        .unwrap()
        .token;
    (svc, owner)
}

#[test]
fn a_backup_with_a_password_brings_the_shop_to_a_new_computer() {
    let (old_dir, new_dir) = (folder("old_pc"), folder("new_pc"));
    let file = {
        let (svc, owner) = new_shop(&old_dir, "blue-lotus-42");
        product(&svc, &owner, "MOVE-1", 5_000, 0);
        svc.run_scheduled_backup_if_due().unwrap().unwrap()
    };
    let blob = std::fs::read(file).unwrap();
    assert!(!blob.windows(13).any(|w| w == b"blue-lotus-42"));

    let svc = PosService::open_with_mode(new_dir.join("shop.db"), false).unwrap();
    let err = svc.restore_at_setup(&blob, "wrong-password").unwrap_err().to_string();
    assert!(err.contains("not correct"), "{}", err);
    let mut broken = blob.clone();
    *broken.last_mut().unwrap() ^= 1;
    assert!(svc.restore_at_setup(&broken, "blue-lotus-42").is_err());
    assert!(svc.needs_setup().unwrap(), "a failed try changes nothing");

    svc.restore_at_setup(&blob, "blue-lotus-42").unwrap();
    let owner = svc.login("owner", "ownerpass1").unwrap().token;
    assert!(svc.list_products(&owner, Some("MOVE-1"), None, false, false).unwrap().len() == 1);
    assert!(svc.restore_at_setup(&blob, "blue-lotus-42").is_err(), "never over an existing shop");

    // The password goes on protecting the backups made here, also after a restart.
    drop(svc);
    let svc = PosService::open_with_mode(new_dir.join("shop.db"), false).unwrap();
    let again = std::fs::read(svc.run_scheduled_backup_if_due().unwrap().unwrap()).unwrap();
    let third_dir = folder("third_pc");
    let third = PosService::open_with_mode(third_dir.join("shop.db"), false).unwrap();
    third.restore_at_setup(&again, "blue-lotus-42").unwrap();
    drop((svc, third));
    for d in [old_dir, new_dir, third_dir] {
        let _ = std::fs::remove_dir_all(d);
    }
}

#[test]
fn a_backup_without_a_password_says_why_it_does_not_open_elsewhere() {
    let (old_dir, new_dir) = (folder("nopw_old"), folder("nopw_new"));
    let (svc, _) = new_shop(&old_dir, "");
    let blob = std::fs::read(svc.run_scheduled_backup_if_due().unwrap().unwrap()).unwrap();
    let other = PosService::open_with_mode(new_dir.join("shop.db"), false).unwrap();
    let err = other.restore_at_setup(&blob, "anything1").unwrap_err().to_string();
    assert!(err.contains("another computer"), "{}", err);
    drop((svc, other));
    let _ = std::fs::remove_dir_all(old_dir);
    let _ = std::fs::remove_dir_all(new_dir);
}

#[test]
fn restoring_and_recovering_work_with_password_backups_on_the_same_computer() {
    let dir = folder("same_pc");
    let path = dir.join("shop.db");
    {
        let svc = PosService::open_with_mode(&path, true).unwrap();
        let su = svc.login("suadmin", "suadmin123").unwrap().token;
        let before = svc.backup_database(&su, "").unwrap();
        assert!(!svc.get_backup_config(&su).unwrap().has_password);
        assert!(svc.set_backup_password(&su, "wrong", "green-field-7").is_err());
        assert!(svc.set_backup_password(&su, "suadmin123", "short").is_err());
        assert!(svc.set_backup_password(&su, "suadmin123", "green-field-7").unwrap().has_password);
        let after = svc.backup_database(&su, "").unwrap();
        let name = |p: &str| std::path::Path::new(p).file_name().unwrap().to_string_lossy().to_string();
        // Neither the older kind nor the new kind asks for the backup password here.
        svc.restore_database(&su, &name(&after), "suadmin123").unwrap();
        svc.restore_database(&su, &name(&before), "suadmin123").unwrap();
        assert!(svc.get_backup_config(&su).unwrap().has_password, "the password outlives a restore");
        svc.backup_database(&su, "").unwrap();
    }
    std::fs::write(dir.join("shop.db.enc"), b"damaged").unwrap();
    std::fs::remove_file(dir.join("shop.db.enc.prev")).unwrap();
    let copy = PosService::find_recovery_copy(&path).unwrap();
    PosService::recover_from_copy(&path, &copy).unwrap();
    PosService::open_with_mode(&path, true).unwrap().login("admin", "admin123").unwrap();
    let _ = std::fs::remove_dir_all(dir);
}
