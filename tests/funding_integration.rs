//! Tests for the Funding engine.
//!
//! `tests/data/funding_cases.json` holds the inputs and
//! `tests/data/funding_expected.json` the full result for each. To re-record
//! after an intentional change:
//!
//! ```sh
//! UPDATE_EXPECTED=1 cargo test --test funding_integration
//! ```
#![cfg(feature = "funding")]

use std::fs;

use serde_json::{json, Value};
use xfingine::funding::{compare, rules, FundingRequest, FundingResult, SetupResult, Source};

const CASES: &str = "tests/data/funding_cases.json";
const EXPECTED: &str = "tests/data/funding_expected.json";

fn cases() -> Vec<(String, FundingRequest)> {
    let raw: Vec<Value> =
        serde_json::from_str(&fs::read_to_string(CASES).expect("read cases")).unwrap();
    raw.into_iter()
        .map(|case| {
            let name = case["name"].as_str().unwrap().to_string();
            (name, serde_json::from_value(case).expect("parse case"))
        })
        .collect()
}

fn case(prefix: &str) -> FundingRequest {
    cases()
        .into_iter()
        .find(|(name, _)| name.starts_with(prefix))
        .expect("case exists")
        .1
}

fn run(request: Value) -> FundingResult {
    compare(&serde_json::from_value(request).expect("parse request")).expect("engine succeeds")
}

fn setup<'a>(result: &'a FundingResult, id: &str) -> &'a SetupResult {
    result.setups.iter().find(|s| s.id == id).expect(id)
}

#[test]
fn matches_recorded_snapshots() {
    let actual: Vec<FundingResult> = cases()
        .iter()
        .map(|(_, request)| compare(request).expect("engine should succeed"))
        .collect();

    if std::env::var("UPDATE_EXPECTED").as_deref() == Ok("1") {
        fs::write(EXPECTED, serde_json::to_string(&actual).unwrap()).expect("write snapshots");
        return;
    }

    let expected: Vec<FundingResult> =
        serde_json::from_str(&fs::read_to_string(EXPECTED).expect("read snapshots")).unwrap();
    assert_eq!(expected.len(), actual.len(), "case count changed");
    for (((name, _), expected), actual) in cases().iter().zip(&expected).zip(&actual) {
        assert_eq!(expected, actual, "snapshot mismatch for case {name:?}");
    }
}

/// The JavaScript prototype's figures, which were in month-6 wealth less 6%
/// inflation, brought to day one instead. The EMI matches a real bank schedule.
#[test]
fn laptop_matches_the_agreed_figures() {
    let result = compare(&case("laptop")).unwrap();
    assert_eq!(result.horizon_months, 6);
    assert_eq!(result.cheapest, "card-a-sell");
    for (id, real_cost) in [
        ("card-a-sell", 252_832),
        ("card-a-emi", 255_216),
        ("card-a-income", 258_192),
        ("card-b-sell", 258_716),
        ("card-b-income", 264_201),
        ("bank-sell", 269_043),
        ("bank-income", 275_903),
    ] {
        assert_eq!(setup(&result, id).real_cost, real_cost, "{id}");
    }
    assert_eq!(setup(&result, "card-b-income").lines.reward, 9_195);

    let emi = setup(&result, "card-a-emi").repayment.as_ref().unwrap();
    assert_eq!(emi.monthly, 43_484);
    let interest: Vec<i64> = emi.schedule.iter().map(|row| row.interest).collect();
    assert_eq!(interest, [3_322, 2_786, 2_244, 1_694, 1_137, 572]);
}

/// The bank's own offer: ₹5,333 a month, ₹5,523 of interest given back.
#[test]
fn phone_matches_the_bank_offer() {
    let result = compare(&case("phone")).unwrap();
    let emi = setup(&result, "emi");
    assert_eq!(emi.repayment.as_ref().unwrap().monthly, 5_333);
    assert_eq!(emi.lines.interest, 5_523);
}

/// Four fees drawn at months 0, 6, 12 and 18 gather interest every month until
/// month 24, and the first EMI falls in month 25.
#[test]
fn a_moratorium_adds_its_interest_to_the_loan() {
    let result = compare(&case("course fees")).unwrap();
    assert_eq!(result.horizon_months, 24 + 180);

    let rate: f64 = 7.5 / 1200.0;
    let owed: f64 = [24, 18, 12, 6]
        .iter()
        .map(|&months| 425_000.0 * (1.0 + rate).powi(months))
        .sum();
    for id in ["loan-1y", "loan-2y", "loan-5y", "loan-10y", "loan-15y"] {
        let loan = setup(&result, id);
        let repayment = loan.repayment.as_ref().unwrap();
        assert_eq!(repayment.owed, owed.round() as i64);
        assert_eq!(repayment.interest_added, repayment.owed - 1_700_000);
        assert_eq!(repayment.schedule[0].month, 25);
        assert_eq!(loan.months[0].month, 25, "nothing is paid before then");
    }
}

/// A pre-EMI pays the interest on what is drawn so far, so the loan does not
/// grow. ₹10 lakh now and ₹10 lakh after 6 months, at 12%, is ₹10,000 a month
/// and then ₹20,000.
#[test]
fn a_pre_emi_pays_the_interest_before_the_emis_start() {
    let loan = |interest: &str| {
        json!({ "id": interest, "type": "loan", "months": 120, "interestRate": 12.0,
                "moratoriumMonths": 12, "moratoriumInterest": interest })
    };
    let result = run(json!({
        "price": 2_000_000.0, "growthRate": 12.0, "incomeRange": "upto50l",
        "stages": [{ "afterMonths": 0, "share": 1 }, { "afterMonths": 6, "share": 1 }],
        "setups": [loan("paid"), loan("added")]
    }));
    let paid = setup(&result, "paid");
    let repayment = paid.repayment.as_ref().unwrap();
    assert_eq!(repayment.owed, 2_000_000);
    assert_eq!(repayment.interest_added, 0);
    assert_eq!(repayment.interest_paid_before, 6 * 10_000 + 6 * 20_000);
    let before: Vec<(u32, i64)> = paid.months[..12]
        .iter()
        .map(|m| (m.month, m.paid))
        .collect();
    let expected: Vec<(u32, i64)> = (1..=12)
        .map(|m| (m, if m <= 6 { 10_000 } else { 20_000 }))
        .collect();
    assert_eq!(before, expected);
    assert_eq!(repayment.schedule[0].month, 13);
    // 120 EMIs of ₹28,694.19, and the pre-EMIs.
    assert_eq!(paid.lines.interest, 1_443_303 + 180_000);

    let added = setup(&result, "added").repayment.as_ref().unwrap();
    assert_eq!(added.interest_paid_before, 0);
    assert!(added.owed > 2_000_000 && added.monthly > repayment.monthly);
}

/// Guarantees that hold whatever the numbers are.
#[test]
fn results_are_internally_consistent() {
    for (name, request) in cases() {
        let result = compare(&request).unwrap();
        let lowest = result.setups.iter().map(|s| s.real_cost).min().unwrap();

        let mut ranks: Vec<u32> = result.setups.iter().map(|s| s.rank).collect();
        ranks.sort_unstable();
        assert_eq!(ranks, (1..=ranks.len() as u32).collect::<Vec<_>>());
        assert_eq!(setup(&result, &result.cheapest).rank, 1);

        for (setup, asked) in result.setups.iter().zip(&request.setups) {
            let at = format!("{name} / {}", setup.id);
            assert_eq!(setup.id, asked.id, "{at}: input order is kept");
            assert_eq!(setup.extra, setup.real_cost - lowest, "{at}");

            let l = &setup.lines;
            assert_eq!(
                l.you_pay,
                l.principal + l.interest + l.interest_gst + l.fee_with_gst + l.tax_on_sale
                    - l.reward,
                "{at}: the lines add up"
            );
            // Each month and each line is rounded by itself, so allow half a
            // rupee for each.
            let paid: i64 = setup.months.iter().map(|m| m.paid).sum();
            let slack = (setup.months.len() as i64 + 6) / 2 + 1;
            assert!((paid - l.you_pay).abs() <= slack, "{at}: months add up");
            assert!(
                setup.months.windows(2).all(|w| w[0].month < w[1].month),
                "{at}: months are in order"
            );
            if setup.sale.is_none() {
                let given_up: i64 = setup.months.iter().map(|m| m.paid_today).sum();
                assert!(
                    (given_up - setup.real_cost).abs() <= slack,
                    "{at}: the months add up to the real cost"
                );
            }
            assert!(setup.months.last().unwrap().month <= result.horizon_months);

            if let Some(repayment) = &setup.repayment {
                let mut balance = repayment.owed;
                for row in &repayment.schedule {
                    assert_eq!(row.emi, row.principal + row.interest, "{at}");
                    assert!(
                        (balance - row.principal - row.outstanding).abs() <= 2,
                        "{at}"
                    );
                    balance = row.outstanding;
                }
                assert_eq!(balance, 0, "{at}: the loan is repaid");
            }
            assert_eq!(
                setup.sale.is_some(),
                matches!(asked.source, Source::Liquidate { .. })
            );
        }
    }
}

/// Two points more from the first EMI: either ₹2,190 more a month, or 64 more
/// months, checked with the standard annuity formulas.
#[test]
fn a_floating_loan_moves_its_emi_or_its_tenure() {
    let mut request = case("course fees");
    request.setups = serde_json::from_value(json!([
        { "id": "emi", "type": "loan", "months": 180, "interestRate": 7.5,
          "moratoriumMonths": 24, "onRateChange": "emi" },
        { "id": "tenure", "type": "loan", "months": 180, "interestRate": 7.5,
          "moratoriumMonths": 24, "onRateChange": "tenure" },
        { "id": "fixed", "type": "loan", "months": 180, "interestRate": 7.5,
          "moratoriumMonths": 24 }
    ]))
    .unwrap();

    // Until rates move, floating or not makes no difference.
    let flat = compare(&request).unwrap();
    for id in ["emi", "tenure"] {
        assert_eq!(setup(&flat, id).lines, setup(&flat, "fixed").lines);
        assert_eq!(setup(&flat, id).repayment, setup(&flat, "fixed").repayment);
    }

    for setup in &mut request.setups[..2] {
        let Source::Loan { rate_changes, .. } = &mut setup.source else {
            panic!("a loan");
        };
        *rate_changes =
            serde_json::from_value(json!([{ "afterMonths": 25, "change": 2 }])).unwrap();
    }
    let result = compare(&request).unwrap();
    let repayment = |id| setup(&result, id).repayment.as_ref().unwrap();

    let (p, r) = (
        repayment("fixed").schedule[0].outstanding as f64,
        9.5 / 1200.0,
    );
    let emi = p * r / (1.0 - (1.0 + r).powi(-179));
    assert_eq!(repayment("emi").monthly, 17_318);
    assert!((repayment("emi").highest as f64 - emi).abs() < 1.0);
    assert_eq!(repayment("emi").schedule.len(), 180);

    let months = -(1.0 - p * r / 17_318.0).ln() / (1.0 + r).ln();
    assert_eq!(repayment("tenure").highest, 17_318);
    assert_eq!(
        repayment("tenure").schedule.len(),
        1 + months.ceil() as usize
    );
    assert_eq!(
        result.horizon_months,
        24 + repayment("tenure").schedule.len() as u32,
        "measured at the end of the loan that ran on"
    );

    assert_eq!(
        repayment("fixed"),
        setup(&flat, "fixed").repayment.as_ref().unwrap()
    );
}

/// An EMI that no longer pays the interest would never end the loan.
#[test]
fn a_kept_emi_is_raised_when_it_would_take_too_long() {
    let result = compare(&case("floating: rates rise so far")).unwrap();
    let repayment = setup(&result, "tenure").repayment.as_ref().unwrap();
    assert!(repayment.highest > repayment.monthly);
    assert_eq!(
        repayment.schedule.len() as u32,
        180 + rules().max_extension_months
    );
    assert_eq!(repayment.schedule.last().unwrap().outstanding, 0);
}

#[test]
fn a_rate_never_falls_below_zero() {
    let result = run(json!({
        "price": 120_000, "growthRate": 0, "incomeRange": "upto50l",
        "setups": [{ "id": "a", "type": "loan", "months": 12, "interestRate": 9,
                     "rateChanges": [{ "afterMonths": 0, "change": -20 }] }]
    }));
    assert_eq!(setup(&result, "a").lines.you_pay, 120_000);
}

/// 0.02 + 0.55 - 0.57 is not quite zero in floating point.
#[test]
fn changes_that_cancel_out_leave_no_interest() {
    let result = run(json!({
        "price": 120_000, "growthRate": 12, "incomeRange": "upto50l",
        "setups": [{ "id": "a", "type": "loan", "months": 12, "interestRate": 0.02,
                     "rateChanges": [{ "afterMonths": 2, "change": 0.55 },
                                     { "afterMonths": 4, "change": -0.57 }] }]
    }));
    let schedule = &setup(&result, "a").repayment.as_ref().unwrap().schedule;
    assert!(schedule[4..]
        .iter()
        .all(|row| row.interest == 0 && row.emi > 9_000 && row.emi < 11_000));
}

/// With no growth, interest or tax, every way costs the price.
#[test]
fn nothing_earned_or_charged_costs_the_price() {
    for setup in compare(&case("nothing earns")).unwrap().setups {
        assert_eq!(setup.real_cost, 100_000, "{}", setup.id);
        assert!(setup.nearly_same);
    }
}

/// Money spent on day one is worth itself, whatever it could have earned, for
/// however long. A fund that grows slower than that is the cheaper one to use.
#[test]
fn paying_on_day_one_costs_the_price() {
    let mut request = case("laptop");
    let mut costs = Vec::new();
    for growth_rate in [0.0, 12.0, 20.0] {
        request.growth_rate = growth_rate;
        let result = compare(&request).unwrap();
        assert_eq!(setup(&result, "bank-income").real_cost, 275_903);
        costs.push(setup(&result, "bank-sell").real_cost);
    }
    assert!(costs.windows(2).all(|w| w[1] < w[0]), "{costs:?}");

    request.setups.push(
        serde_json::from_value(
            json!({ "id": "long", "type": "loan", "months": 60, "interestRate": 11 }),
        )
        .unwrap(),
    );
    let result = compare(&request).unwrap();
    assert_eq!(setup(&result, "bank-income").real_cost, 275_903);
}

/// The gap in wealth given up is what one is really ahead by. Keep ₹10 lakh
/// invested and pay the EMIs, or spend it: what is left at the end is the lead.
#[test]
fn the_gap_in_wealth_given_up_is_how_far_one_is_ahead() {
    let ask = |horizon: u32| {
        run(json!({
            "price": 1_000_000, "growthRate": 14, "incomeRange": "upto50l", "inflationRates": [6, 0],
            "horizonMonths": horizon,
            "setups": [
                { "id": "outright", "type": "cashflow", "payVia": { "type": "bank" } },
                { "id": "3y", "type": "loan", "months": 36, "interestRate": 9 },
                { "id": "7y", "type": "loan", "months": 84, "interestRate": 9 }
            ]
        }))
    };
    // An earlier date than the longest loan's end changes nothing.
    assert_eq!(ask(12), ask(84));
    for (horizon, end) in [(0, 84), (180, 180)] {
        let result = ask(horizon);
        assert_eq!(result.horizon_months, end);
        let outright = setup(&result, "outright");
        for id in ["3y", "7y"] {
            let loan = setup(&result, id);
            let monthly = 1.14_f64.powf(1.0 / 12.0);
            let mut kept = 1_000_000.0;
            for month in 1..=end {
                let paid = loan.months.iter().find(|m| m.month == month);
                kept = kept * monthly - paid.map_or(0.0, |m| m.paid as f64);
            }
            let ahead = (outright.wealth_given_up - loan.wealth_given_up) as f64;
            assert!((kept - ahead).abs() < 200.0, "{id}: {kept} {ahead}");
            let real = &loan.wealth_given_up_in_todays_prices;
            let deflated = loan.wealth_given_up as f64 / 1.06_f64.powf(f64::from(end) / 12.0);
            assert!((real[0] as f64 - deflated).abs() <= 1.0);
            assert_eq!(real[1], loan.wealth_given_up);
            for (index, total) in loan.you_pay_in_todays_prices.iter().enumerate() {
                let sum: i64 = loan
                    .months
                    .iter()
                    .map(|m| m.paid_in_todays_prices[index])
                    .sum();
                assert!((sum - total).abs() <= loan.months.len() as i64);
            }
        }
    }
}

/// Month by month, money paid grows to the wealth given up, whoever pays and
/// however. Until it is asked for, it is left out and changes nothing else.
#[test]
fn growth_by_month_ends_at_the_wealth_given_up() {
    let ask = |by_month: bool| {
        run(json!({
            "price": 1_000_000, "growthRate": 11, "incomeRange": "upto50l", "inflationRates": [6],
            "growthByMonth": by_month,
            "stages": [{ "afterMonths": 0, "share": 1 }, { "afterMonths": 12, "share": 1 }],
            "setups": [
                { "id": "income", "type": "cashflow", "payVia": { "type": "bank" } },
                { "id": "sell", "type": "liquidate", "payVia": { "type": "bank" },
                  "fund": { "taxType": "equity1y", "longTerm": true, "profitPct": 40, "growthRate": 9 } },
                { "id": "loan", "type": "loan", "months": 60, "interestRate": 9, "moratoriumMonths": 12 }
            ]
        }))
    };
    let mut result = ask(true);
    for setup in &mut result.setups {
        let owed = std::mem::take(&mut setup.owed_by_month);
        if let Some(repayment) = &setup.repayment {
            assert_eq!(owed.len() as u32, result.horizon_months + 1);
            // Half is drawn on day one, and the rest a year later, on top of
            // the interest on the first half.
            assert_eq!((owed[0].owed, owed[12].owed), (500_000, repayment.owed));
            assert!(owed[11].owed > 500_000 && owed[11].owed < 550_000);
            for row in &repayment.schedule {
                assert_eq!(owed[row.month as usize].owed, row.outstanding);
            }
            let real = owed[12].owed_in_todays_prices[0] as f64;
            assert!((real - repayment.owed as f64 / 1.06).abs() <= 1.0);
        } else {
            assert!(owed.is_empty());
        }
        let growth = std::mem::take(&mut setup.growth_by_month);
        assert_eq!(growth.len() as u32, result.horizon_months + 1);
        assert_eq!(
            growth[0].worth,
            setup
                .months
                .first()
                .filter(|m| m.month == 0)
                .map_or(0, |m| m.paid)
        );
        let last = growth.last().unwrap();
        assert_eq!(last.month, result.horizon_months);
        assert!(
            (last.worth - setup.wealth_given_up).abs() <= 1,
            "{}",
            setup.id
        );
        let real = setup.wealth_given_up_in_todays_prices[0];
        assert!((last.worth_in_todays_prices[0] - real).abs() <= 1);
    }
    assert_eq!(result, ask(false));
}

/// Payments come from income, so nothing is sold and nothing is taxed: a year at
/// 10% turns 110 into 100, at any income. Selling a fund that grows like the rest
/// costs the price, and the tax on the sale.
#[test]
fn growth_that_is_never_sold_is_not_taxed() {
    let ask = |income: &str| {
        run(json!({
            "price": 1_100_000, "growthRate": 10, "incomeRange": income,
            "stages": [{ "afterMonths": 0, "share": 1 }, { "afterMonths": 12, "share": 10 }],
            "setups": [
                { "id": "income", "type": "cashflow", "payVia": { "type": "bank" } },
                { "id": "sell", "type": "liquidate", "payVia": { "type": "bank" },
                  "fund": { "taxType": "slab", "longTerm": true, "profitPct": 0, "growthRate": 10 } },
                { "id": "long", "type": "loan", "months": 60, "interestRate": 9, "moratoriumMonths": 12 }
            ]
        }))
    };
    let result = ask("upto50l");
    let cost: f64 = 100_000.0 + 1_000_000.0 / 1.1;
    assert_eq!(setup(&result, "income").real_cost, cost.round() as i64);
    // Only the units kept for the second part have gained, and only they are taxed.
    let sell = setup(&result, "sell");
    let tax = sell.sale.unwrap().tax as f64;
    assert!(tax > 0.0);
    assert!((sell.real_cost as f64 - (cost + tax / 1.1)).abs() <= 1.0);
    for id in ["income", "long"] {
        assert_eq!(
            setup(&result, id).real_cost,
            setup(&ask("above2cr"), id).real_cost
        );
    }
}

/// Inflation is shown and never ranked by, and the last of 12 equal payments is
/// worth a year less of it.
#[test]
fn inflation_restates_amounts_and_changes_nothing_else() {
    let mut request = case("course fees");
    let plain = compare(&request).unwrap();
    request.inflation_rates = vec![0.0, 6.0, 12.0];
    let mut result = compare(&request).unwrap();
    for setup in &mut result.setups {
        let prices = std::mem::take(&mut setup.you_pay_in_todays_prices);
        assert!((prices[0] - setup.lines.you_pay).abs() <= 1, "{}", setup.id);
        assert!(prices[0] > prices[1] && prices[1] > prices[2]);
        let wealth = std::mem::take(&mut setup.wealth_given_up_in_todays_prices);
        assert_eq!(wealth[0], setup.wealth_given_up);
        assert!(wealth[0] > wealth[1] && wealth[1] > wealth[2]);
        for month in &mut setup.months {
            let paid = std::mem::take(&mut month.paid_in_todays_prices);
            assert_eq!(paid[0], month.paid);
        }
    }
    assert_eq!(result, plain);

    let result = run(json!({
        "price": 120_000, "growthRate": 12, "incomeRange": "upto50l", "inflationRates": [6],
        "setups": [{ "id": "a", "type": "loan", "months": 12, "interestRate": 0 },
                   { "id": "b", "type": "cashflow", "payVia": { "type": "bank" } }]
    }));
    let expected: f64 = (1..=12)
        .map(|m| 10_000.0 / 1.06_f64.powf(f64::from(m) / 12.0))
        .sum();
    assert_eq!(
        setup(&result, "a").you_pay_in_todays_prices,
        [expected.round() as i64]
    );
    assert_eq!(setup(&result, "b").you_pay_in_todays_prices, [120_000]);
}

/// A longer loan costs less when money grows faster than the interest rate,
/// and more when it grows slower.
#[test]
fn longer_loans_follow_the_gap_between_growth_and_interest() {
    let mut request = case("course fees");
    let costs = |request: &FundingRequest| -> Vec<i64> {
        let result = compare(request).unwrap();
        result.setups[1..].iter().map(|s| s.real_cost).collect()
    };
    assert!(costs(&request).windows(2).all(|w| w[1] < w[0]));
    request.growth_rate = 5.0;
    assert!(costs(&request).windows(2).all(|w| w[1] > w[0]));
}

/// One part paid once is the same as no stages at all.
#[test]
fn a_single_stage_changes_nothing() {
    let mut request = case("laptop");
    let plain = compare(&request).unwrap();
    request.stages = serde_json::from_value(json!([{ "afterMonths": 0, "share": 100 }])).unwrap();
    assert_eq!(compare(&request).unwrap(), plain);
}

/// ₹1 lakh as 10%, 60% and 30%: each part is paid, drawn and rewarded as itself.
#[test]
fn stages_can_be_uneven() {
    let card = json!({ "type": "card", "reward":
        { "type": "points", "points": 1, "perSpend": 40_000, "pointValue": 100 } });
    let result = run(json!({
        "price": 100_000, "growthRate": 12, "incomeRange": "upto50l",
        "stages": [{ "afterMonths": 0, "share": 10 }, { "afterMonths": 2, "share": 60 },
                   { "afterMonths": 9, "share": 30 }],
        "setups": [
            { "id": "bank", "type": "cashflow", "payVia": { "type": "bank" } },
            { "id": "card", "type": "cashflow", "payVia": card },
            { "id": "loan", "type": "loan", "months": 12, "interestRate": 12,
              "moratoriumMonths": 9, "moratoriumInterest": "paid" }
        ]
    }));
    let paid = |id: &str| -> Vec<(u32, i64)> {
        let months = &setup(&result, id).months;
        months.iter().map(|m| (m.month, m.paid)).collect()
    };
    assert_eq!(paid("bank"), [(0, 10_000), (2, 60_000), (9, 30_000)]);
    // Only the ₹60,000 part has a full block of ₹40,000.
    assert_eq!(paid("card"), [(1, 10_000), (3, 59_900), (10, 30_000)]);
    assert_eq!(setup(&result, "card").lines.reward, 100);
    // 1% a month on what is drawn.
    assert_eq!(paid("loan")[..3], [(1, 100), (2, 100), (3, 700)]);
    let loan = setup(&result, "loan").repayment.as_ref().unwrap();
    assert_eq!((loan.owed, loan.interest_paid_before), (100_000, 5_100));
}

/// A part block of spending earns no points, and points follow the discount.
#[test]
fn points_count_full_blocks_after_the_discount() {
    let card = json!({ "type": "card", "reward":
        { "type": "points", "points": 5, "perSpend": 150, "pointValue": 1 } });
    let result = run(json!({
        "price": 100_000, "growthRate": 12, "incomeRange": "upto50l",
        "setups": [
            { "id": "full", "type": "cashflow", "payVia": card },
            { "id": "off", "type": "cashflow", "payVia": card, "discount": 5000 }
        ]
    }));
    assert_eq!(setup(&result, "full").lines.reward, 666 * 5);
    assert_eq!(setup(&result, "off").lines.reward, 633 * 5);
}

#[test]
fn rates_include_surcharge_and_cess() {
    let rates: Vec<_> = rules()
        .income_ranges
        .iter()
        .map(|r| (r.slab_rate, r.stcg_rate, r.ltcg_rate))
        .collect();
    assert_eq!(
        rates,
        [
            (31.2, 20.8, 13.0),
            (34.32, 22.88, 14.3),
            (35.88, 23.92, 14.95),
            (39.0, 23.92, 14.95),
        ]
    );
}

#[test]
fn bad_input_names_the_field() {
    let good = json!({
        "price": 100_000, "growthRate": 12, "incomeRange": "upto50l",
        "setups": [
            { "id": "a", "type": "cashflow", "payVia": { "type": "bank" } },
            { "id": "b", "type": "loan", "months": 12, "interestRate": 9 },
            { "id": "c", "type": "liquidate", "payVia": { "type": "card", "reward":
                { "type": "points", "points": 1, "perSpend": 100, "pointValue": 1 } },
              "fund": { "taxType": "slab", "longTerm": false, "profitPct": 10, "growthRate": 7 } }
        ]
    });
    run(good.clone());

    for (pointer, value, message) in [
        ("/price", json!(0), "price"),
        ("/growthRate", json!(51), "growthRate"),
        ("/inflationRates", json!([6, -1]), "inflationRates[1]"),
        ("/setups", json!([]), "setups"),
        ("/setups/1/id", json!("a"), "setups[1].id"),
        ("/setups/0/discount", json!(100_000), "setups[0].discount"),
        ("/setups/1/months", json!(0), "setups[1].months"),
        ("/setups/1/months", json!(601), "601 months"),
        (
            "/setups/1/interestRate",
            json!(-1),
            "setups[1].interestRate",
        ),
        (
            "/setups/1/processingFee",
            json!(-1),
            "setups[1].processingFee",
        ),
        (
            "/setups/2/fund/profitPct",
            json!(101),
            "setups[2].fund.profitPct",
        ),
        (
            "/setups/2/payVia/reward/perSpend",
            json!(0),
            "setups[2].payVia.reward.perSpend",
        ),
        (
            "/setups/2/payVia/reward/points",
            json!(90),
            "setups[2].payVia.reward is worth",
        ),
        (
            "/stages",
            json!([{ "afterMonths": 0, "share": 0 }]),
            "stages[0].share",
        ),
        (
            "/stages",
            json!([{ "afterMonths": 0, "share": 1 }, { "afterMonths": 0, "share": 1 }]),
            "stages[1].afterMonths",
        ),
        (
            "/stages",
            json!([{ "afterMonths": 3, "share": 1 }]),
            "stages[0].afterMonths",
        ),
        (
            "/stages",
            json!([{ "afterMonths": 0, "share": 1 }, { "afterMonths": 6, "share": 1 }]),
            "setups[1].moratoriumMonths",
        ),
        (
            "/setups/1/rateChanges",
            json!([{ "afterMonths": 6, "change": 61 }]),
            "setups[1].rateChanges[0].change",
        ),
        (
            "/setups/1/rateChanges",
            json!([{ "afterMonths": 6, "change": 1 }, { "afterMonths": 6, "change": 1 }]),
            "setups[1].rateChanges[1].afterMonths",
        ),
        (
            "/setups/1/rateChanges",
            json!([{ "afterMonths": 6, "change": 30 }, { "afterMonths": 9, "change": 30 }]),
            "setups[1].interestRate",
        ),
    ] {
        let mut bad = good.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        let slot = bad.pointer_mut(parent).unwrap();
        match slot {
            Value::Object(map) => map.insert(key.into(), value.clone()),
            other => panic!("{pointer}: {other}"),
        };
        let error = compare(&serde_json::from_value(bad).unwrap())
            .expect_err(pointer)
            .to_string();
        assert!(error.contains(message), "{pointer} {value}: {error}");
    }

    let staged_emi = json!({
        "price": 100_000, "growthRate": 12, "incomeRange": "upto50l",
        "stages": [{ "afterMonths": 0, "share": 1 }, { "afterMonths": 6, "share": 1 }],
        "setups": [{ "id": "a", "type": "emi", "kind": "card", "months": 6, "interestRate": 16 }]
    });
    let error = compare(&serde_json::from_value(staged_emi).unwrap()).unwrap_err();
    assert!(error.to_string().contains("setups[0].type"), "{error}");
}
