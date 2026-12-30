//! The Funding computation.
//!
//! Real cost is every payment, brought back to day one at the payer's growth
//! rate. Payments come from income, so no investment is sold to make them: what
//! a payment gives up is being invested itself. Paying the whole price from the
//! bank on day one therefore costs exactly the price, and every rupee paid later
//! costs less. No tax is taken on that growth, since nothing is sold. Tax counts
//! only where a setup does sell something, on the day it is sold.

use std::collections::{BTreeMap, HashSet};

use super::model::{
    EmiKind, EmiRow, Fund, FundingRequest, FundingResult, IncomeRangeRates, Lines, MonthGrown,
    MonthOwed, MonthPaid, MoratoriumInterest, OnRateChange, PayVia, RateChange, Repayment, Reward,
    Sale, Setup, SetupResult, Source, TaxType,
};
use super::rules::{
    CARD_DUE_MONTHS, EMI_INTEREST_GST, FEE_GST, LTCG_EXEMPTION, MAX_EXTENSION_MONTHS, TAX_YEAR,
};
use crate::emi::{payment_for, principal_for, MAX_LOAN_MONTHS};
use crate::error::{Result, XfingineError};
use crate::num::to_rupees;

/// A gap to the cheapest below this share of the price is "nearly the same".
const NEARLY_SAME: f64 = 0.0025;
/// The common date when nothing is repaid over time.
const HORIZON_WITHOUT_EMI: u32 = 12;
const MAX_RATE: f64 = 50.0;
const MAX_INTEREST_RATE: f64 = 60.0;
const MAX_REWARD_PCT: f64 = 50.0;

/// Growth of one rupee over `months` at an annual percentage rate.
fn grow(months: u32, annual_rate: f64) -> f64 {
    (1.0 + annual_rate / 100.0).powf(f64::from(months) / 12.0)
}

/// How gains on one kind of investment are taxed for this payer.
#[derive(Clone, Copy)]
struct GainsTax {
    kind: TaxType,
    rates: IncomeRangeRates,
}

impl GainsTax {
    fn is_long_term(&self, held: u32) -> bool {
        self.kind
            .rule()
            .long_term_after_months
            .is_some_and(|after| held > after)
    }

    /// The rate as a fraction, for something held this many months.
    fn rate(&self, held: u32) -> f64 {
        let percent = if self.is_long_term(held) {
            self.rates.ltcg_rate
        } else if self.kind == TaxType::Equity1Y {
            self.rates.stcg_rate
        } else {
            self.rates.slab_rate
        };
        percent / 100.0
    }

    /// The part of `exemption` that can be used on a gain held this long.
    fn exemption(&self, held: u32, exemption: f64) -> f64 {
        if self.kind.rule().exempt && self.is_long_term(held) {
            exemption
        } else {
            0.0
        }
    }
}

/// A part of the price, and when it falls due.
#[derive(Clone, Copy)]
struct Due {
    month: u32,
    /// Its share, out of `total` for all the parts.
    share: f64,
    total: f64,
}

impl Due {
    /// This part of an amount.
    fn of(&self, amount: f64) -> f64 {
        amount * self.share / self.total
    }
}

/// When the price falls due: on day one, unless it is paid in stages.
fn due(request: &FundingRequest) -> Vec<Due> {
    if request.stages.is_empty() {
        return vec![Due {
            month: 0,
            share: 1.0,
            total: 1.0,
        }];
    }
    let total = request.stages.iter().map(|stage| stage.share).sum();
    request
        .stages
        .iter()
        .map(|stage| Due {
            month: stage.after_months,
            share: stage.share,
            total,
        })
        .collect()
}

/// What every setup shares.
struct Context {
    price: f64,
    due: Vec<Due>,
    growth_rate: f64,
    rates: IncomeRangeRates,
    horizon: u32,
}

impl Context {
    /// What money leaving in a month gives up, as an amount on day one.
    fn given_up(&self, month: u32, amount: f64) -> f64 {
        amount / grow(month, self.growth_rate)
    }

    /// What an amount on day one grows to by the horizon.
    fn at_horizon(&self, amount: f64) -> f64 {
        amount * grow(self.horizon, self.growth_rate)
    }
}

/// A setup worked out in full precision, before anything is rounded.
struct Outcome {
    real_cost: f64,
    lines: Lines,
    sale: Option<Sale>,
    repayment: Option<Repayment>,
    /// Rupees leaving, by month.
    flows: Vec<(u32, f64)>,
    /// What the money that leaves would have grown at.
    growth_rate: f64,
    /// What is still owed after each month, from day one until it is paid back.
    balances: Vec<f64>,
}

/// Round each line, then total the rounded lines, so that a table of them
/// always adds up.
fn lines(principal: f64, interest: f64, gst: f64, fee: f64, tax: f64, reward: f64) -> Lines {
    let mut lines = Lines {
        principal: to_rupees(principal),
        interest: to_rupees(interest),
        interest_gst: to_rupees(gst),
        fee_with_gst: to_rupees(fee),
        tax_on_sale: to_rupees(tax),
        reward: to_rupees(reward),
        you_pay: 0,
    };
    lines.you_pay = lines.principal
        + lines.interest
        + lines.interest_gst
        + lines.fee_with_gst
        + lines.tax_on_sale
        - lines.reward;
    lines
}

/// Work out what every setup really costs and rank them.
///
/// # Errors
///
/// Returns [`XfingineError::InvalidInput`] naming the offending field, such as
/// `setups[2].interestRate`, and [`XfingineError::TenureTooLong`] when a setup
/// runs beyond [`MAX_LOAN_MONTHS`].
pub fn compare(request: &FundingRequest) -> Result<FundingResult> {
    validate(request)?;

    let due = due(request);
    // Worked out before the horizon, since a floating loan can end later than
    // its tenure.
    let debts: Vec<Option<Repaid>> = request
        .setups
        .iter()
        .map(|setup| debt(request, &due, setup).map(repay))
        .collect();
    let context = Context {
        price: request.price,
        horizon: horizon(request, &due, &debts).max(request.horizon_months.unwrap_or(0)),
        due,
        growth_rate: request.growth_rate,
        rates: request.income_range.rates(),
    };

    let outcomes: Vec<Outcome> = request
        .setups
        .iter()
        .zip(debts)
        .map(|(setup, repaid)| {
            let payable = context.price - setup.discount;
            match (&setup.source, repaid) {
                (Source::Cashflow { pay_via }, _) => cashflow(&context, payable, pay_via),
                (Source::Liquidate { pay_via, fund }, _) => {
                    liquidate(&context, payable, pay_via, fund)
                }
                (_, Some(repaid)) => Outcome {
                    real_cost: given_up(&context, &repaid.flows),
                    lines: repaid.lines,
                    sale: None,
                    repayment: Some(repaid.repayment),
                    flows: repaid.flows,
                    growth_rate: context.growth_rate,
                    balances: repaid.balances,
                },
                (_, None) => unreachable!("an EMI or a loan is always a debt"),
            }
        })
        .collect();

    let mut order: Vec<usize> = (0..outcomes.len()).collect();
    order.sort_by(|&a, &b| outcomes[a].real_cost.total_cmp(&outcomes[b].real_cost));
    let cheapest = order[0];
    let lowest = outcomes[cheapest].real_cost;
    let mut ranks = vec![0_u32; outcomes.len()];
    for (position, &index) in order.iter().enumerate() {
        ranks[index] = position as u32 + 1;
    }

    let setups = request
        .setups
        .iter()
        .zip(outcomes)
        .zip(ranks)
        .map(|((setup, outcome), rank)| SetupResult {
            id: setup.id.clone(),
            rank,
            real_cost: to_rupees(outcome.real_cost),
            extra: to_rupees(outcome.real_cost) - to_rupees(lowest),
            nearly_same: outcome.real_cost - lowest < NEARLY_SAME * context.price,
            wealth_given_up: to_rupees(context.at_horizon(outcome.real_cost)),
            wealth_given_up_in_todays_prices: request
                .inflation_rates
                .iter()
                .map(|&rate| {
                    to_rupees(context.at_horizon(outcome.real_cost) / grow(context.horizon, rate))
                })
                .collect(),
            lines: outcome.lines,
            you_pay_in_todays_prices: request
                .inflation_rates
                .iter()
                .map(|&rate| in_todays_prices(&outcome.flows, rate))
                .collect(),
            sale: outcome.sale,
            repayment: outcome.repayment,
            months: monthly(&context, &outcome.flows, &request.inflation_rates),
            growth_by_month: if request.growth_by_month {
                grown(
                    context.horizon,
                    &outcome.flows,
                    outcome.growth_rate,
                    &request.inflation_rates,
                )
            } else {
                Vec::new()
            },
            owed_by_month: if request.growth_by_month {
                still_owed(context.horizon, &outcome.balances, &request.inflation_rates)
            } else {
                Vec::new()
            },
        })
        .collect();

    Ok(FundingResult {
        tax_year: TAX_YEAR.into(),
        horizon_months: context.horizon,
        cheapest: request.setups[cheapest].id.clone(),
        setups,
    })
}

/// The month by which every setup is over: the end of the longest one.
fn horizon(request: &FundingRequest, due: &[Due], debts: &[Option<Repaid>]) -> u32 {
    let last_due = due.last().map_or(0, |part| part.month);
    let mut end = if debts.iter().all(Option::is_none) {
        HORIZON_WITHOUT_EMI
    } else {
        0
    };
    for (setup, repaid) in request.setups.iter().zip(debts) {
        end = end.max(match (&setup.source, repaid) {
            (Source::Cashflow { pay_via } | Source::Liquidate { pay_via, .. }, _) => {
                last_due + delay(pay_via)
            }
            (_, Some(repaid)) => repaid.end,
            (_, None) => 0,
        });
    }
    end
}

/// Months between paying the seller and the money leaving the bank.
fn delay(pay_via: &PayVia) -> u32 {
    match pay_via {
        PayVia::Bank => 0,
        PayVia::Card { .. } => CARD_DUE_MONTHS,
    }
}

/// The card reward on one payment, in rupees.
fn reward_on(paid: f64, pay_via: &PayVia) -> f64 {
    match pay_via {
        PayVia::Bank | PayVia::Card { reward: None } => 0.0,
        PayVia::Card {
            reward: Some(Reward::Percent { percent }),
        } => paid * percent / 100.0,
        PayVia::Card {
            reward:
                Some(Reward::Points {
                    points,
                    per_spend,
                    point_value,
                }),
        } => (paid / per_spend + 1e-9).floor() * points * point_value,
    }
}

fn cashflow(context: &Context, payable: f64, pay_via: &PayVia) -> Outcome {
    let mut rewards = 0.0;
    let flows: Vec<(u32, f64)> = context
        .due
        .iter()
        .map(|due| {
            let part = due.of(payable);
            let reward = reward_on(part, pay_via);
            rewards += reward;
            (due.month + delay(pay_via), part - reward)
        })
        .collect();
    Outcome {
        real_cost: given_up(context, &flows),
        lines: lines(payable, 0.0, 0.0, 0.0, 0.0, rewards),
        sale: None,
        repayment: None,
        flows,
        growth_rate: context.growth_rate,
        balances: Vec::new(),
    }
}

/// What payments from cashflow give up, as one amount on day one.
fn given_up(context: &Context, flows: &[(u32, f64)]) -> f64 {
    flows
        .iter()
        .map(|&(month, amount)| context.given_up(month, amount))
        .sum()
}

fn liquidate(context: &Context, payable: f64, pay_via: &PayVia, fund: &Fund) -> Outcome {
    let tax = GainsTax {
        kind: fund.tax_type,
        rates: context.rates,
    };
    let held_at_first_sale = match fund.tax_type.rule().long_term_after_months {
        None => 0,
        Some(after) if fund.long_term => after + 12,
        Some(after) => after / 2,
    };
    // The same amount of exemption is taken to be free in every year.
    let yearly_exemption = (LTCG_EXEMPTION - fund.exemption_used).max(0.0);

    let mut flows = Vec::with_capacity(context.due.len());
    let (mut sold, mut tax_now, mut value, mut reward_value) = (0.0, 0.0, 0.0, 0.0);
    let mut rewards = 0.0;
    let (mut year, mut exemption_left) = (0, yearly_exemption);

    for part_due in &context.due {
        let (due, part) = (part_due.month, part_due.of(payable));
        let reward = reward_on(part, pay_via);
        rewards += reward;
        // Sales come one year of exemption at a time, counted from the first.
        if due / 12 != year {
            year = due / 12;
            exemption_left = yearly_exemption;
        }
        let held = held_at_first_sale + due;
        // Units kept until a later sale keep gaining, so more of it is profit.
        let profit = 1.0 - (1.0 - fund.profit_pct / 100.0) / grow(due, fund.growth_rate);
        let exemption = tax.exemption(held, exemption_left);
        let gross = gross_sale(part, profit, tax.rate(held), exemption);
        exemption_left -= exemption.min(gross * profit);

        let month = due + delay(pay_via);
        let remaining = context.horizon - month;
        sold += gross;
        tax_now += gross - part;
        value += gross * grow(remaining, fund.growth_rate);
        reward_value += reward * grow(remaining, fund.growth_rate);
        flows.push((month, gross - reward));
    }

    Outcome {
        real_cost: context.given_up(context.horizon, value - reward_value),
        lines: lines(payable, 0.0, 0.0, 0.0, tax_now, rewards),
        sale: Some(Sale {
            sold: to_rupees(sold),
            tax: to_rupees(tax_now),
            value_at_horizon: to_rupees(value),
        }),
        repayment: None,
        flows,
        growth_rate: fund.growth_rate,
        balances: Vec::new(),
    }
}

/// The sale that leaves `needed` after tax on its profit.
fn gross_sale(needed: f64, profit: f64, rate: f64, exemption: f64) -> f64 {
    if needed * profit <= exemption {
        return needed;
    }
    (needed - rate * exemption) / (1.0 - rate * profit)
}

/// Money owed, and the terms it is paid back on.
struct Debt {
    borrowed: f64,
    /// `borrowed`, with any interest added before the first EMI.
    owed: f64,
    /// What is owed after each month before the first EMI, from day one.
    balances: Vec<f64>,
    /// Interest paid before the first EMI, by month.
    pre_emis: Vec<(u32, f64)>,
    interest: Interest,
    months: u32,
    gst_rate: f64,
    /// The first EMI falls one month after this one.
    after: u32,
    /// When the fee is paid, and how much before GST.
    fee: (u32, f64),
}

/// The interest rate through the life of a debt.
struct Interest {
    /// Annual percentage on day one.
    start: f64,
    /// Empty for a fixed rate.
    changes: Vec<RateChange>,
    on_change: OnRateChange,
}

impl Interest {
    fn fixed(rate: f64) -> Self {
        Self {
            start: rate,
            changes: Vec::new(),
            on_change: OnRateChange::Emi,
        }
    }

    /// The rate charged for a month, as a monthly fraction.
    fn monthly(&self, month: u32) -> f64 {
        let moved: f64 = self
            .changes
            .iter()
            .take_while(|c| c.after_months < month)
            .map(|c| c.change)
            .sum();
        // To a millionth of a percent: changes that cancel out must leave zero,
        // not the 1e-17 that adding fractions can, which no EMI formula survives.
        let rate = ((self.start + moved) * 1e6).round() / 1e6;
        rate.max(0.0) / 100.0 / 12.0
    }
}

/// The debt a setup takes on, if it is one that borrows.
fn debt(request: &FundingRequest, due: &[Due], setup: &Setup) -> Option<Debt> {
    let payable = request.price - setup.discount;
    match &setup.source {
        Source::Cashflow { .. } | Source::Liquidate { .. } => None,
        Source::Emi {
            kind,
            months,
            interest_rate,
            processing_fee,
        } => {
            let interest = Interest::fixed(*interest_rate);
            let owed = match kind {
                EmiKind::NoCost => {
                    principal_for(payable / f64::from(*months), interest.monthly(1), *months)
                }
                EmiKind::Card => payable,
            };
            Some(Debt {
                borrowed: owed,
                owed,
                balances: vec![owed],
                pre_emis: Vec::new(),
                interest,
                months: *months,
                gst_rate: EMI_INTEREST_GST,
                after: 0,
                // Billed with the first EMI.
                fee: (1, *processing_fee),
            })
        }
        Source::Loan {
            months,
            interest_rate,
            rate_changes,
            on_rate_change,
            processing_fee,
            moratorium_months,
            moratorium_interest,
        } => {
            let interest = Interest {
                start: *interest_rate,
                changes: rate_changes.clone(),
                on_change: *on_rate_change,
            };
            // Each part gathers interest from the month it is drawn.
            let mut owed = 0.0;
            let mut pre_emis = Vec::new();
            let mut balances = Vec::new();
            for month in 0..=*moratorium_months {
                if month > 0 {
                    let grown = owed * interest.monthly(month);
                    match moratorium_interest {
                        MoratoriumInterest::Added => owed += grown,
                        MoratoriumInterest::Paid => pre_emis.push((month, grown)),
                    }
                }
                if let Some(part) = due.iter().find(|part| part.month == month) {
                    owed += part.of(payable);
                }
                balances.push(owed);
            }
            Some(Debt {
                borrowed: payable,
                owed,
                balances,
                pre_emis,
                interest,
                months: *months,
                gst_rate: 0.0,
                after: *moratorium_months,
                fee: (0, *processing_fee),
            })
        }
    }
}

/// A debt paid back in full.
struct Repaid {
    lines: Lines,
    repayment: Repayment,
    flows: Vec<(u32, f64)>,
    /// What is owed after each month, from day one.
    balances: Vec<f64>,
    /// The month of the last EMI.
    end: u32,
}

fn repay(debt: Debt) -> Repaid {
    let keeps_emi = debt.interest.on_change == OnRateChange::Tenure;
    let longest = if keeps_emi {
        (debt.months + MAX_EXTENSION_MONTHS).min(MAX_LOAN_MONTHS - debt.after)
    } else {
        debt.months
    };

    let mut rate = debt.interest.monthly(debt.after + 1);
    let mut emi = payment_for(debt.owed, rate, debt.months);
    let (first_emi, mut highest) = (emi, emi);

    let fee = debt.fee.1 * (1.0 + FEE_GST / 100.0);
    let paid_before: f64 = debt.pre_emis.iter().map(|&(_, paid)| paid).sum();
    let mut flows = vec![(debt.fee.0, fee)];
    flows.extend(&debt.pre_emis);
    let mut schedule = Vec::with_capacity(debt.months as usize);
    let mut balance = debt.owed;
    let mut balances = debt.balances;
    let (mut total_paid, mut total_gst) = (paid_before, 0.0);
    let mut end = debt.after;

    for index in 1..=longest {
        let month = debt.after + index;
        let now = debt.interest.monthly(month);
        if now != rate {
            rate = now;
            // Over the months left; when the EMI is kept, that is only the
            // least it can be.
            let needed = payment_for(balance, rate, longest + 1 - index);
            emi = if keeps_emi { emi.max(needed) } else { needed };
            highest = highest.max(emi);
        }
        let interest = balance * rate;
        // Within a paisa, so that rounding cannot leave one more EMI of nothing.
        let last = index == longest || (keeps_emi && balance + interest <= emi + 0.01);
        let paid = if last && keeps_emi {
            balance + interest
        } else {
            emi
        };
        balance = if last {
            0.0
        } else {
            balance - (paid - interest)
        };

        balances.push(balance);

        let gst = interest * debt.gst_rate / 100.0;
        total_paid += paid;
        total_gst += gst;
        flows.push((month, paid + gst));
        schedule.push(EmiRow {
            month,
            emi: to_rupees(paid),
            // Derived, so the row always splits exactly.
            principal: to_rupees(paid) - to_rupees(interest),
            interest: to_rupees(interest),
            gst: to_rupees(gst),
            outstanding: to_rupees(balance),
        });
        end = month;
        if last {
            break;
        }
    }

    Repaid {
        lines: lines(
            debt.borrowed,
            total_paid - debt.borrowed,
            total_gst,
            fee,
            0.0,
            0.0,
        ),
        repayment: Repayment {
            monthly: to_rupees(first_emi),
            highest: to_rupees(highest),
            interest_added: to_rupees(debt.owed - debt.borrowed),
            interest_paid_before: to_rupees(paid_before),
            owed: to_rupees(debt.owed),
            schedule,
        },
        flows,
        balances,
        end,
    }
}

/// Payments with inflation taken out, back to day one.
fn in_todays_prices(flows: &[(u32, f64)], inflation_rate: f64) -> i64 {
    let total: f64 = flows
        .iter()
        .map(|&(month, amount)| amount / grow(month, inflation_rate))
        .sum();
    to_rupees(total)
}

/// Add up what is paid in each month, leaving out months with nothing.
fn monthly(context: &Context, flows: &[(u32, f64)], inflation_rates: &[f64]) -> Vec<MonthPaid> {
    let mut by_month: BTreeMap<u32, f64> = BTreeMap::new();
    for &(month, amount) in flows {
        *by_month.entry(month).or_default() += amount;
    }
    by_month
        .into_iter()
        .filter(|&(_, paid)| paid != 0.0)
        .map(|(month, paid)| MonthPaid {
            month,
            paid: to_rupees(paid),
            paid_today: to_rupees(context.given_up(month, paid)),
            paid_in_todays_prices: inflation_rates
                .iter()
                .map(|&rate| to_rupees(paid / grow(month, rate)))
                .collect(),
        })
        .collect()
}

/// What everything paid so far would have grown to, month by month.
fn grown(
    horizon: u32,
    flows: &[(u32, f64)],
    growth_rate: f64,
    inflation_rates: &[f64],
) -> Vec<MonthGrown> {
    let month_of_growth = grow(1, growth_rate);
    let mut paid = vec![0.0; horizon as usize + 1];
    for &(month, amount) in flows {
        paid[month as usize] += amount;
    }
    let mut worth = 0.0;
    (0..=horizon)
        .zip(paid)
        .map(|(month, paid)| {
            worth = worth * month_of_growth + paid;
            MonthGrown {
                month,
                worth: to_rupees(worth),
                worth_in_todays_prices: inflation_rates
                    .iter()
                    .map(|&rate| to_rupees(worth / grow(month, rate)))
                    .collect(),
            }
        })
        .collect()
}

/// What is owed month by month, which is nothing once it is paid back.
fn still_owed(horizon: u32, balances: &[f64], inflation_rates: &[f64]) -> Vec<MonthOwed> {
    if balances.is_empty() {
        return Vec::new();
    }
    (0..=horizon)
        .map(|month| {
            let owed = balances.get(month as usize).copied().unwrap_or(0.0);
            MonthOwed {
                month,
                owed: to_rupees(owed),
                owed_in_todays_prices: inflation_rates
                    .iter()
                    .map(|&rate| to_rupees(owed / grow(month, rate)))
                    .collect(),
            }
        })
        .collect()
}

fn invalid(message: String) -> XfingineError {
    XfingineError::InvalidInput(message)
}

fn within(value: f64, field: &str, min: f64, max: f64) -> Result<()> {
    // Written so that NaN fails too.
    if value >= min && value <= max {
        Ok(())
    } else {
        Err(invalid(format!("{field} must be between {min} and {max}")))
    }
}

fn not_negative(value: f64, field: &str) -> Result<()> {
    if value.is_finite() && value >= 0.0 {
        Ok(())
    } else {
        Err(invalid(format!("{field} must be zero or greater")))
    }
}

fn tenure(months: u64) -> Result<()> {
    if months > u64::from(MAX_LOAN_MONTHS) {
        return Err(XfingineError::TenureTooLong {
            months,
            max: MAX_LOAN_MONTHS,
        });
    }
    Ok(())
}

fn validate(request: &FundingRequest) -> Result<()> {
    if !request.price.is_finite() || request.price <= 0.0 {
        return Err(invalid("price must be greater than zero".into()));
    }
    within(request.growth_rate, "growthRate", 0.0, MAX_RATE)?;
    for (index, &rate) in request.inflation_rates.iter().enumerate() {
        within(rate, &format!("inflationRates[{index}]"), 0.0, MAX_RATE)?;
    }

    for (index, stage) in request.stages.iter().enumerate() {
        let field = |name: &str| format!("stages[{index}].{name}");
        if !stage.share.is_finite() || stage.share <= 0.0 {
            return Err(invalid(format!(
                "{} must be greater than zero",
                field("share")
            )));
        }
        if index == 0 && stage.after_months != 0 {
            return Err(invalid(format!("{} must be 0", field("afterMonths"))));
        }
        if index > 0 && stage.after_months <= request.stages[index - 1].after_months {
            return Err(invalid(format!(
                "{} must be later than the stage before it",
                field("afterMonths")
            )));
        }
    }
    tenure(u64::from(request.horizon_months.unwrap_or(0)))?;
    let due = due(request);
    let last_due = due.last().map_or(0, |part| part.month);
    // One month to spare, for a card bill on the last part.
    tenure(u64::from(last_due) + u64::from(CARD_DUE_MONTHS))?;

    if request.setups.is_empty() {
        return Err(invalid("setups must have at least one setup".into()));
    }
    let mut ids = HashSet::new();
    for (index, setup) in request.setups.iter().enumerate() {
        let at = |field: &str| format!("setups[{index}].{field}");
        if !ids.insert(setup.id.as_str()) {
            return Err(invalid(format!("{} is used twice", at("id"))));
        }
        not_negative(setup.discount, &at("discount"))?;
        if setup.discount >= request.price {
            return Err(invalid(format!(
                "{} must be less than the price",
                at("discount")
            )));
        }
        let payable = request.price - setup.discount;
        let validate_card = |pay_via: &PayVia| {
            due.iter()
                .try_for_each(|part| validate_pay_via(pay_via, part.of(payable), &at))
        };

        match &setup.source {
            Source::Cashflow { pay_via } => validate_card(pay_via)?,
            Source::Liquidate { pay_via, fund } => {
                validate_card(pay_via)?;
                within(fund.profit_pct, &at("fund.profitPct"), 0.0, 100.0)?;
                within(fund.growth_rate, &at("fund.growthRate"), 0.0, MAX_RATE)?;
                not_negative(fund.exemption_used, &at("fund.exemptionUsed"))?;
            }
            Source::Emi {
                months,
                interest_rate,
                processing_fee,
                ..
            } => {
                if due.len() > 1 {
                    return Err(invalid(format!(
                        "{} cannot be emi when the price is paid in stages",
                        at("type")
                    )));
                }
                validate_debt(*months, 0, *interest_rate, *processing_fee, &at)?;
            }
            Source::Loan {
                months,
                interest_rate,
                rate_changes,
                processing_fee,
                moratorium_months,
                ..
            } => {
                validate_debt(
                    *months,
                    *moratorium_months,
                    *interest_rate,
                    *processing_fee,
                    &at,
                )?;
                if *moratorium_months < last_due {
                    return Err(invalid(format!(
                        "{} must be at least {last_due}, when the last stage is paid",
                        at("moratoriumMonths")
                    )));
                }
                validate_rate_changes(rate_changes, *interest_rate, &at)?;
            }
        }
    }
    Ok(())
}

fn validate_debt(
    months: u32,
    moratorium: u32,
    interest_rate: f64,
    fee: f64,
    at: &dyn Fn(&str) -> String,
) -> Result<()> {
    if months == 0 {
        return Err(invalid(format!(
            "{} must be greater than zero",
            at("months")
        )));
    }
    tenure(u64::from(months) + u64::from(moratorium))?;
    within(interest_rate, &at("interestRate"), 0.0, MAX_INTEREST_RATE)?;
    not_negative(fee, &at("processingFee"))
}

fn validate_rate_changes(
    changes: &[RateChange],
    interest_rate: f64,
    at: &dyn Fn(&str) -> String,
) -> Result<()> {
    let mut rate = interest_rate;
    for (index, change) in changes.iter().enumerate() {
        let field = |name: &str| at(&format!("rateChanges[{index}].{name}"));
        within(
            change.change,
            &field("change"),
            -MAX_INTEREST_RATE,
            MAX_INTEREST_RATE,
        )?;
        if index > 0 && change.after_months <= changes[index - 1].after_months {
            return Err(invalid(format!(
                "{} must be later than the change before it",
                field("afterMonths")
            )));
        }
        rate += change.change;
        if rate > MAX_INTEREST_RATE {
            return Err(invalid(format!(
                "{} rises above {MAX_INTEREST_RATE} with rateChanges",
                at("interestRate")
            )));
        }
    }
    Ok(())
}

fn validate_pay_via(pay_via: &PayVia, paid: f64, at: &dyn Fn(&str) -> String) -> Result<()> {
    let PayVia::Card {
        reward: Some(reward),
    } = pay_via
    else {
        return Ok(());
    };
    match reward {
        Reward::Percent { percent } => {
            within(*percent, &at("payVia.reward.percent"), 0.0, MAX_REWARD_PCT)
        }
        Reward::Points {
            points,
            per_spend,
            point_value,
        } => {
            not_negative(*points, &at("payVia.reward.points"))?;
            not_negative(*point_value, &at("payVia.reward.pointValue"))?;
            if !per_spend.is_finite() || *per_spend < 1.0 {
                return Err(invalid(format!(
                    "{} must be 1 or more",
                    at("payVia.reward.perSpend")
                )));
            }
            if reward_on(paid, pay_via) > paid * MAX_REWARD_PCT / 100.0 {
                return Err(invalid(format!(
                    "{} is worth more than {MAX_REWARD_PCT}% of the payment",
                    at("payVia.reward")
                )));
            }
            Ok(())
        }
    }
}
