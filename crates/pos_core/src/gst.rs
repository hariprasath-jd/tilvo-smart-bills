use crate::error::{PosError, PosResult};
use crate::models::{
    DiscountType, HsnSummaryRow, Product, QuotedLine, SaleQuote, SupplyType,
};
use std::collections::BTreeMap;

/// Input line paired with the resolved product from SQLite.
pub struct PricingLine<'a> {
    pub product: &'a Product,
    pub qty: f64,
    pub unit_price_paise: i64,
    pub line_discount_paise: i64,
}

/// Max line gross allowed (Rs. 10,000 crore = 1e13 paise), safely inside i64 & i128.
const MAX_LINE_GROSS_PAISE: i128 = 1_000_000_000_000;

/// Exact half-away-from-zero integer calculation for `(a * b) / d` (where `d > 0`).
fn mul_div_round_i128(a: i128, b: i128, d: i128) -> PosResult<i64> {
    if d <= 0 {
        return Err(PosError::Validation("Division by zero in GST calculation".into()));
    }
    let num = a
        .checked_mul(b)
        .ok_or_else(|| PosError::Validation("Arithmetic overflow in GST calculation".into()))?;
    let rounded = if num >= 0 {
        (num + d / 2) / d
    } else {
        (num - d / 2) / d
    };
    i64::try_from(rounded)
        .map_err(|_| PosError::Validation("Calculated amount exceeds supported range".into()))
}

/// Round half-away-from-zero for f64 -> i64 (only used to convert user input `qty` / `discount_value` once).
fn round_i64(v: f64) -> i64 {
    if v >= 0.0 {
        (v + 0.5).floor() as i64
    } else {
        (v - 0.5).ceil() as i64
    }
}

/// Split total GST paise into CGST/SGST (intra-state) or IGST (inter-state).
fn split_tax(total_tax_paise: i64, supply_type: &SupplyType) -> (i64, i64, i64) {
    match supply_type {
        SupplyType::Intra => {
            let cgst = total_tax_paise / 2;
            let sgst = total_tax_paise - cgst;
            (cgst, sgst, 0)
        }
        SupplyType::Inter => (0, 0, total_tax_paise),
    }
}

/// Compute a full GST-compliant retail quote in exact integer paise (using i128 intermediate math).
/// 40% is the top GST rate since 22 September 2025.
pub const MAX_GST_RATE_BPS: i32 = 4000;

pub fn compute_quote(
    lines: &[PricingLine<'_>],
    supply_type: &SupplyType,
    discount_type: &DiscountType,
    discount_value: f64,
    tax_inclusive: bool,
    round_off_enabled: bool,
) -> PosResult<SaleQuote> {
    if lines.is_empty() {
        return Err(PosError::Validation("Cart is empty".to_string()));
    }
    if !discount_value.is_finite() || discount_value < 0.0 {
        return Err(PosError::Validation(
            "Discount value must be a valid non-negative number".to_string(),
        ));
    }
    if matches!(discount_type, DiscountType::Percent) && discount_value > 100.0 {
        return Err(PosError::Validation(
            "Percentage discount cannot exceed 100%".to_string(),
        ));
    }

    let mut subtotal_paise: i64 = 0;
    let mut line_discount_total_paise: i64 = 0;
    let mut gross_per_line: Vec<i64> = Vec::with_capacity(lines.len());
    let mut line_disc_per_line: Vec<i64> = Vec::with_capacity(lines.len());
    let mut qty_milli_per_line: Vec<i64> = Vec::with_capacity(lines.len());
    let mut net_after_line: Vec<i64> = Vec::with_capacity(lines.len());

    for l in lines {
        if !l.qty.is_finite() || l.qty <= 0.0 {
            return Err(PosError::Validation(format!(
                "Invalid quantity for {}",
                l.product.name
            )));
        }
        let qty_milli_f = l.qty * 1000.0;
        if !qty_milli_f.is_finite() || qty_milli_f > (i64::MAX / 4) as f64 {
            return Err(PosError::Validation(format!(
                "Quantity too large for {}",
                l.product.name
            )));
        }
        let qty_milli = round_i64(qty_milli_f);
        if qty_milli < 1 {
            return Err(PosError::Validation(format!(
                "Quantity must be at least 0.001 for {}",
                l.product.name
            )));
        }
        if l.unit_price_paise < 0 {
            return Err(PosError::Validation(format!(
                "Invalid unit price for {}",
                l.product.name
            )));
        }
        if l.line_discount_paise < 0 {
            return Err(PosError::Validation(format!(
                "Line discount cannot be negative for {}",
                l.product.name
            )));
        }
        if !(0..=MAX_GST_RATE_BPS).contains(&l.product.gst_rate_bps) {
            return Err(PosError::Validation(format!(
                "Invalid GST rate ({:.2}%) for {}. Must be between 0% and 40%.",
                l.product.gst_rate_bps as f64 / 100.0,
                l.product.name
            )));
        }
        let gross_num = (l.unit_price_paise as i128)
            .checked_mul(qty_milli as i128)
            .ok_or_else(|| PosError::Validation(format!("Line amount too large for {}", l.product.name)))?;
        let gross_i128 = (gross_num + 500) / 1000;
        if gross_i128 > MAX_LINE_GROSS_PAISE {
            return Err(PosError::Validation(format!(
                "Line amount too large for {}",
                l.product.name
            )));
        }
        let gross = gross_i128 as i64;
        let ld = l.line_discount_paise.min(gross);
        let net = gross - ld;
        subtotal_paise = subtotal_paise
            .checked_add(gross)
            .ok_or_else(|| PosError::Validation("Subtotal overflow".to_string()))?;
        line_discount_total_paise = line_discount_total_paise
            .checked_add(ld)
            .ok_or_else(|| PosError::Validation("Discount total overflow".to_string()))?;
        gross_per_line.push(gross);
        line_disc_per_line.push(ld);
        qty_milli_per_line.push(qty_milli);
        net_after_line.push(net);
    }

    let mut total_net_before_bill_disc: i64 = 0;
    for &n in &net_after_line {
        total_net_before_bill_disc = total_net_before_bill_disc
            .checked_add(n)
            .ok_or_else(|| PosError::Validation("Bill total overflow".to_string()))?;
    }

    let bill_discount_paise: i64 = match discount_type {
        DiscountType::None => 0,
        DiscountType::Flat => {
            if discount_value * 100.0 > (i64::MAX / 4) as f64 {
                total_net_before_bill_disc
            } else {
                round_i64(discount_value * 100.0)
                    .max(0)
                    .min(total_net_before_bill_disc)
            }
        }
        DiscountType::Percent => {
            let pct_scaled = round_i64(discount_value * 10_000.0).clamp(0, 1_000_000);
            mul_div_round_i128(
                total_net_before_bill_disc as i128,
                pct_scaled as i128,
                1_000_000,
            )?
            .min(total_net_before_bill_disc)
        }
    };

    // Allocate bill discount proportionally using exact i128 math, absorbing rounding remainder on last non-zero line.
    let mut allocated_shares = vec![0i64; lines.len()];
    if bill_discount_paise > 0 && total_net_before_bill_disc > 0 {
        let mut remaining = bill_discount_paise;
        let last_nonzero_idx = net_after_line.iter().rposition(|&v| v > 0).unwrap_or(0);
        for (i, &net) in net_after_line.iter().enumerate() {
            if net == 0 {
                continue;
            }
            if i == last_nonzero_idx {
                let take = remaining.min(net);
                allocated_shares[i] = take;
                remaining -= take;
            } else {
                let share = mul_div_round_i128(
                    bill_discount_paise as i128,
                    net as i128,
                    total_net_before_bill_disc as i128,
                )?
                .min(net)
                .min(remaining);
                allocated_shares[i] = share;
                remaining -= share;
            }
        }
        if remaining > 0 {
            for i in (0..lines.len()).rev() {
                if remaining == 0 {
                    break;
                }
                let headroom = (net_after_line[i] - allocated_shares[i]).max(0);
                if headroom > 0 {
                    let extra = remaining.min(headroom);
                    allocated_shares[i] += extra;
                    remaining -= extra;
                }
            }
        }
    }

    let mut quoted_lines = Vec::with_capacity(lines.len());
    let mut taxable_total = 0i64;
    let mut cgst_total = 0i64;
    let mut sgst_total = 0i64;
    let mut igst_total = 0i64;
    let mut before_round_total = 0i64;

    let mut hsn_map: BTreeMap<(String, i32), HsnSummaryRow> = BTreeMap::new();

    for (i, l) in lines.iter().enumerate() {
        let qty_rounded = qty_milli_per_line[i] as f64 / 1000.0;
        let gross = gross_per_line[i];
        let ld = line_disc_per_line[i];
        let bd_share = allocated_shares[i];
        let effective_amount = (net_after_line[i] - bd_share).max(0);
        let rate_bps = l.product.gst_rate_bps as i64;

        let (taxable, tax) = if rate_bps == 0 || effective_amount == 0 {
            (effective_amount, 0)
        } else if tax_inclusive {
            let tax = mul_div_round_i128(
                effective_amount as i128,
                rate_bps as i128,
                10_000 + rate_bps as i128,
            )?;
            (effective_amount - tax, tax)
        } else {
            let tax = mul_div_round_i128(effective_amount as i128, rate_bps as i128, 10_000)?;
            (effective_amount, tax)
        };

        let (cgst, sgst, igst) = split_tax(tax, supply_type);
        let line_total = taxable
            .checked_add(cgst)
            .and_then(|v| v.checked_add(sgst))
            .and_then(|v| v.checked_add(igst))
            .ok_or_else(|| PosError::Validation("Line total overflow".to_string()))?;

        taxable_total = taxable_total
            .checked_add(taxable)
            .ok_or_else(|| PosError::Validation("Taxable total overflow".to_string()))?;
        cgst_total = cgst_total
            .checked_add(cgst)
            .ok_or_else(|| PosError::Validation("CGST total overflow".to_string()))?;
        sgst_total = sgst_total
            .checked_add(sgst)
            .ok_or_else(|| PosError::Validation("SGST total overflow".to_string()))?;
        igst_total = igst_total
            .checked_add(igst)
            .ok_or_else(|| PosError::Validation("IGST total overflow".to_string()))?;
        before_round_total = before_round_total
            .checked_add(line_total)
            .ok_or_else(|| PosError::Validation("Grand total overflow".to_string()))?;

        let hsn_key = (
            if l.product.hsn_code.trim().is_empty() {
                "N/A".to_string()
            } else {
                l.product.hsn_code.trim().to_string()
            },
            rate_bps as i32,
        );
        let entry = hsn_map.entry(hsn_key.clone()).or_insert(HsnSummaryRow {
            hsn_code: hsn_key.0,
            gst_rate_bps: hsn_key.1,
            total_qty: 0.0,
            taxable_paise: 0,
            cgst_paise: 0,
            sgst_paise: 0,
            igst_paise: 0,
            total_tax_paise: 0,
        });
        entry.total_qty = ((entry.total_qty + qty_rounded) * 1000.0).round() / 1000.0;
        entry.taxable_paise += taxable;
        entry.cgst_paise += cgst;
        entry.sgst_paise += sgst;
        entry.igst_paise += igst;
        entry.total_tax_paise += tax;

        quoted_lines.push(QuotedLine {
            product_id: l.product.id,
            sku: l.product.sku.clone(),
            name: l.product.name.clone(),
            hsn_code: l.product.hsn_code.clone(),
            unit: l.product.unit.clone(),
            qty: qty_rounded,
            unit_price_paise: l.unit_price_paise,
            gross_paise: gross,
            line_discount_paise: ld,
            bill_discount_share_paise: bd_share,
            gst_rate_bps: rate_bps as i32,
            taxable_paise: taxable,
            cgst_paise: cgst,
            sgst_paise: sgst,
            igst_paise: igst,
            total_paise: line_total,
        });
    }

    let grand_total_paise = if round_off_enabled {
        // Indian retail rounding to nearest Rs. 1 (100 paise)
        let rem = before_round_total % 100;
        if rem >= 50 {
            before_round_total + (100 - rem)
        } else {
            before_round_total - rem
        }
    } else {
        before_round_total
    };
    let round_off_paise = grand_total_paise - before_round_total;
    let total_tax_paise = cgst_total + sgst_total + igst_total;

    Ok(SaleQuote {
        supply_type: supply_type.clone(),
        tax_inclusive,
        no_gst: false,
        lines: quoted_lines,
        hsn_summary: hsn_map.into_values().collect(),
        subtotal_paise,
        line_discount_total_paise,
        bill_discount_paise,
        discount_paise: line_discount_total_paise + bill_discount_paise,
        taxable_paise: taxable_total,
        cgst_paise: cgst_total,
        sgst_paise: sgst_total,
        igst_paise: igst_total,
        total_tax_paise,
        before_round_paise: before_round_total,
        round_off_paise,
        grand_total_paise,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_product(id: i64, price_paise: i64, gst_rate_bps: i32, hsn: &str) -> Product {
        Product {
            id,
            sku: format!("SKU{}", id),
            barcode: format!("890000{}", id),
            name: format!("Item {}", id),
            category: "General".into(),
            hsn_code: hsn.into(),
            unit: "pcs".into(),
            price_paise,
            cost_paise: price_paise / 2,
            gst_rate_bps,
            stock_qty: 100.0,
            low_stock_threshold: 5.0,
            active: true,
            updated_at: String::new(),
            suppliers: Vec::new(),
        }
    }

    #[test]
    fn inclusive_intra_state_gst_extracts_exact_cgst_sgst() {
        let p = sample_product(1, 11800, 1800, "3401"); // Rs. 118.00 incl. 18% GST
        let lines = vec![PricingLine {
            product: &p,
            qty: 2.0,
            unit_price_paise: 11800,
            line_discount_paise: 0,
        }];
        let q = compute_quote(&lines, &SupplyType::Intra, &DiscountType::None, 0.0, true, false)
            .unwrap();
        assert_eq!(q.subtotal_paise, 23600);
        assert_eq!(q.taxable_paise, 20000);
        assert_eq!(q.cgst_paise, 1800);
        assert_eq!(q.sgst_paise, 1800);
        assert_eq!(q.igst_paise, 0);
        assert_eq!(q.grand_total_paise, 23600);
    }

    #[test]
    fn exclusive_inter_state_gst_adds_igst() {
        let p = sample_product(1, 10000, 1200, "1905"); // Rs. 100.00 + 12% IGST
        let lines = vec![PricingLine {
            product: &p,
            qty: 3.0,
            unit_price_paise: 10000,
            line_discount_paise: 0,
        }];
        let q = compute_quote(&lines, &SupplyType::Inter, &DiscountType::None, 0.0, false, true)
            .unwrap();
        assert_eq!(q.taxable_paise, 30000);
        assert_eq!(q.igst_paise, 3600);
        assert_eq!(q.cgst_paise, 0);
        assert_eq!(q.sgst_paise, 0);
        assert_eq!(q.grand_total_paise, 33600);
    }

    #[test]
    fn bill_percent_discount_and_round_off() {
        let p = sample_product(1, 10050, 500, "1006");
        let lines = vec![PricingLine {
            product: &p,
            qty: 1.0,
            unit_price_paise: 10050,
            line_discount_paise: 0,
        }];
        let q = compute_quote(
            &lines,
            &SupplyType::Intra,
            &DiscountType::Percent,
            10.0,
            true,
            true,
        )
        .unwrap();
        assert_eq!(q.bill_discount_paise, 1005);
        assert_eq!(q.before_round_paise, 9045);
        assert_eq!(q.grand_total_paise, 9000);
        assert_eq!(q.round_off_paise, -45);
    }
}
